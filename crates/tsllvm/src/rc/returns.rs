//! A function that answers something its arguments already hold, answering
//! it without a reference of its own.
//!
//! `getMergedSymbol(c, s)` hands back `s` or what `c.mergedSymbols` holds for
//! it. A counted answer is owned, so the body incremented whatever it chose
//! and every caller released it again once it had read a flag off it, and for
//! a class that can reach itself that release is a candidate for the cycle
//! collector as well. Nothing in between needed the reference: the caller was
//! holding `c` and `s` the whole time, and nothing it did could have taken the
//! answer out of either.
//!
//! The body is `<name>.borrowed`, which answers at +0, and under its old name a
//! thunk with the old signature for everything that cannot see the new one:
//! the vtable slots, the witnesses and a function held as a value. What the
//! answer depends on is its *provenance*: the parameters it was read off and
//! the effect keys whose writes could take it out of what holds it,
//! `Checker.mergedSymbols` and the values of a `Map` of symbols here. A caller
//! that holds the arguments, and calls nothing that may write those keys while
//! the answer is live, borrows it outright; one that cannot takes the
//! reference itself where the call returns, which is the increment the body
//! used to make, moved. Swift's guaranteed results are the shape, and
//! `effects.rs` is what makes the caller's half answerable.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use super::{counted, live_out_sets, retained_locals, statement_effects, terminator_reads, terminator_writes, written_locals};
use crate::effects::{Effect, Effects};
use crate::mir::*;
use crate::ty::Ty;

/// What the twin of a body is called, and what says a call answers at +0.
pub const SUFFIX: &str = ".borrowed";

/// What a body's answer depends on: the positions of the parameters holding
/// it, and the writes that could take it out of what holds it.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Held {
    pub roots: Vec<usize>,
    pub keys: Vec<Effect>,
}

impl Held {
    fn join(&mut self, other: &Held) {
        for r in &other.roots {
            if !self.roots.contains(r) {
                self.roots.push(*r);
            }
        }
        for k in &other.keys {
            if !self.keys.contains(k) {
                self.keys.push(k.clone());
            }
        }
    }
}

/// Where a local's value came from, as far as what holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Prov {
    /// Not reached yet.
    Unknown,
    /// `undefined` or `null`, which nothing has to hold.
    Absent,
    /// Held by what a parameter reaches, through these keys.
    Held(Held),
    /// Made here, or by something this cannot see into.
    Owned,
}

impl Prov {
    fn join(&mut self, other: &Prov) {
        *self = match (std::mem::replace(self, Prov::Unknown), other) {
            (Prov::Owned, _) | (_, Prov::Owned) => Prov::Owned,
            (Prov::Unknown, o) => o.clone(),
            (s, Prov::Unknown) => s,
            (Prov::Absent, o) => o.clone(),
            (s, Prov::Absent) => s,
            (Prov::Held(mut a), Prov::Held(b)) => {
                a.join(b);
                Prov::Held(a)
            }
        };
    }
}

/// Every twin, by the name of the body it was made from.
pub type Twins = HashMap<String, Held>;

/// The twin a call names, by its own name, where it names one.
fn twin_of<'a>(func: &Callee, twins: &'a Twins) -> Option<(&'a str, &'a Held)> {
    let Callee::Static(name) = func else { return None };
    let name = name.trim_start_matches('@');
    let name = name.strip_suffix(SUFFIX).unwrap_or(name);
    twins.get_key_value(name).map(|(k, h)| (k.as_str(), h))
}

/// Whether a call answers at +0.
pub fn answers_borrowed(func: &Callee) -> bool {
    matches!(func, Callee::Static(name) if name.ends_with(SUFFIX))
}

/// The definitions of every local, each as the statement or call that made it.
enum Def<'a> {
    Rv(&'a RValue),
    Call(&'a Callee, &'a [Operand]),
    /// Written by a terminator this cannot read a value out of.
    Opaque,
}

fn defs(body: &Body) -> Vec<Vec<Def<'_>>> {
    let mut out: Vec<Vec<Def>> = std::iter::repeat_with(Vec::new).take(body.locals.len()).collect();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                out[*l as usize].push(match rv {
                    RValue::Call { func, args } => Def::Call(func, args),
                    _ => Def::Rv(rv),
                });
            }
        }
        match &blk.term {
            Term::Call { func, args, dest: Some(Place::Local(l)), .. } => out[*l as usize].push(Def::Call(func, args)),
            t => {
                if let Some(l) = terminator_writes(t) {
                    out[l as usize].push(Def::Opaque);
                }
            }
        }
    }
    out
}

/// The provenance of every local, to a fixed point over the copies.
fn provenance(body: &Body, fx: &Effects, twins: &Twins) -> Vec<Prov> {
    let n = body.locals.len();
    let written = written_locals(body);
    let defs = defs(body);
    let mut prov = vec![Prov::Unknown; n];
    for (i, &p) in body.params.iter().enumerate() {
        let d = &body.locals[p as usize];
        prov[p as usize] = if written.contains(&p) || d.boxed || d.cell {
            Prov::Owned
        } else {
            Prov::Held(Held { roots: vec![i], keys: Vec::new() })
        };
    }
    let through = |prov: &[Prov], base: LocalId, key: Option<Effect>| -> Prov {
        match &prov[base as usize] {
            Prov::Held(h) => {
                let mut h = h.clone();
                if let Some(k) = key
                    && !h.keys.contains(&k)
                {
                    h.keys.push(k);
                }
                Prov::Held(h)
            }
            Prov::Unknown => Prov::Unknown,
            Prov::Absent | Prov::Owned => Prov::Owned,
        }
    };
    for _ in 0..64 {
        let mut changed = false;
        for l in 0..n {
            if body.params.contains(&(l as LocalId)) || prov[l] == Prov::Owned {
                continue;
            }
            let mut p = Prov::Unknown;
            for def in &defs[l] {
                let one = match def {
                    Def::Rv(RValue::Use(Operand::Const(Const::Undef | Const::Null))) => Prov::Absent,
                    Def::Rv(RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))))
                    | Def::Rv(RValue::Load(Place::Local(m)))
                    | Def::Rv(RValue::SumGet { value: Operand::Copy(Place::Local(m)), .. })
                    | Def::Rv(RValue::SumRetag { value: Operand::Copy(Place::Local(m)), .. }) => {
                        if body.locals[*m as usize].boxed || body.locals[*m as usize].cell {
                            Prov::Owned
                        } else {
                            prov[*m as usize].clone()
                        }
                    }
                    Def::Rv(RValue::Load(Place::Field { base, owner, index })) => {
                        through(&prov, *base, Some(Effect::Field(fx.field_key(owner, *index))))
                    }
                    Def::Rv(RValue::Load(Place::Index { base, .. })) => match body.ty_of(*base).inner() {
                        Ty::Array(e) => through(&prov, *base, Some(Effect::Elements(fx.elem_key(e)))),
                        _ => Prov::Owned,
                    },
                    // What a `Map` lookup's slot holds, which the map holds.
                    Def::Rv(RValue::Load(Place::Cell(slot))) => match body.locals[*slot as usize].borrows {
                        Some(map) => match body.ty_of(map).inner() {
                            Ty::Map(_, v) | Ty::Dict(v) => {
                                through(&prov, map, Some(Effect::MapValues(fx.elem_key(v))))
                            }
                            _ => Prov::Owned,
                        },
                        None => Prov::Owned,
                    },
                    Def::Call(func, args) => match twin_of(func, twins) {
                        Some((_, held)) => {
                            let mut out = Held { roots: Vec::new(), keys: held.keys.clone() };
                            let mut p = Prov::Held(out.clone());
                            for &r in &held.roots {
                                match args.get(r) {
                                    Some(Operand::Copy(Place::Local(a))) if !body.locals[*a as usize].boxed => {
                                        p.join(&prov[*a as usize]);
                                    }
                                    Some(Operand::Const(_)) => {}
                                    _ => p = Prov::Owned,
                                }
                            }
                            if let Prov::Held(h) = &mut p {
                                out.join(h);
                                *h = out;
                            }
                            p
                        }
                        None => Prov::Owned,
                    },
                    _ => Prov::Owned,
                };
                p.join(&one);
            }
            if p != Prov::Unknown && p != prov[l] {
                prov[l] = p;
                changed = true;
            }
        }
        if !changed {
            return prov;
        }
    }
    vec![Prov::Owned; n]
}

/// The locals whose values reach a `return`: the operands, and every local one
/// of them is a copy of.
fn returned(body: &Body) -> Option<HashSet<LocalId>> {
    let mut out: HashSet<LocalId> = HashSet::default();
    for blk in &body.blocks {
        match &blk.term {
            Term::Return(Some(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)))) => {
                out.insert(*l);
            }
            Term::Return(Some(Operand::Const(Const::Undef | Const::Null)) | None) => {}
            Term::Return(Some(_)) => return None,
            _ => {}
        }
    }
    Some(out)
}

/// The group: `seeds`, and every local whose every definition is a copy of a
/// member or holds nothing, closed backwards from what a member is a copy of
/// when `backwards` and forwards to what is a copy of a member otherwise.
fn copies(body: &Body, seeds: HashSet<LocalId>, backwards: bool) -> HashSet<LocalId> {
    let defs = defs(body);
    let copy_of = |d: &Def| match d {
        Def::Rv(RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))))
        | Def::Rv(RValue::Load(Place::Local(m))) => Some(*m),
        _ => None,
    };
    let absent = |d: &Def| matches!(d, Def::Rv(RValue::Use(Operand::Const(Const::Undef | Const::Null))));
    let mut group = seeds;
    let mut changed = true;
    while changed {
        changed = false;
        for (l, ds) in defs.iter().enumerate() {
            let l = l as LocalId;
            if backwards {
                if !group.contains(&l) {
                    continue;
                }
                for d in ds {
                    if let Some(m) = copy_of(d)
                        && group.insert(m)
                    {
                        changed = true;
                    }
                }
            } else if !group.contains(&l)
                && !ds.is_empty()
                && ds.iter().all(|d| absent(d) || copy_of(d).is_some_and(|m| group.contains(&m)))
                && ds.iter().any(|d| copy_of(d).is_some())
            {
                group.insert(l);
                changed = true;
            }
        }
    }
    group
}

/// Whether nothing that could take a value out of what holds it runs anywhere
/// a local of `region` is live, and no local of `roots` is assigned there.
///
/// `defining` are the calls that make a member, by block and statement, the
/// terminator being the statement count: their own effects came before the
/// value existed, and the body answering it proved it held when it answered.
fn region_holds(
    body: &Body,
    region: &HashSet<LocalId>,
    roots: &HashSet<LocalId>,
    keys: &[Effect],
    fx: &Effects,
    defining: &HashSet<(usize, usize)>,
) -> bool {
    let live_out = live_out_sets(body);
    let any_field = keys.iter().any(|k| matches!(k, Effect::Field(_)));
    let any_map = keys.iter().any(|k| matches!(k, Effect::MapValues(_)));
    let call_leaves = |func: &Callee, args: &[Operand]| -> bool {
        if args.iter().any(|o| matches!(o, Operand::Move(_))) {
            return false;
        }
        let s = fx.of_call(body, func, args);
        !s.all && !keys.iter().any(|k| s.may(k))
    };
    let writes_a_key = |k: &StmtKind| -> bool {
        match k {
            StmtKind::Assign(Place::Field { owner: owner @ FieldOwner::Class(_), index, .. }, _) => {
                keys.contains(&Effect::Field(fx.field_key(owner, *index)))
            }
            StmtKind::Assign(Place::Field { .. }, _) => any_field,
            StmtKind::Assign(Place::Index { base, .. }, _) => match body.ty_of(*base).inner() {
                Ty::Array(e) => keys.contains(&Effect::Elements(fx.elem_key(e))),
                _ => false,
            },
            StmtKind::Assign(Place::Cell(_), _) => any_map,
            StmtKind::Assign(Place::Local(w), _) if roots.contains(w) => true,
            _ => false,
        }
    };
    let in_region = |l: &LocalId| region.contains(l);
    for (bi, blk) in body.blocks.iter().enumerate() {
        let mut live: HashSet<LocalId> = live_out.get(&(bi as BlockId)).cloned().unwrap_or_default();
        let ends = terminator_reads(&blk.term);
        let touched = ends.iter().any(in_region) || live.iter().any(in_region);
        match &blk.term {
            Term::Call { func, args, dest, .. } => {
                let defines = defining.contains(&(bi, blk.stmts.len()));
                let after: Vec<LocalId> = live
                    .iter()
                    .copied()
                    .filter(|l| region.contains(l) && Some(Place::Local(*l)) != *dest)
                    .collect();
                let read = ends.iter().any(in_region);
                let matters = if defines { !after.is_empty() } else { touched };
                if matters && (!call_leaves(func, args) || matches!(dest, Some(Place::Local(d)) if roots.contains(d))) {
                    return false;
                }
                if !defines && read && !call_leaves(func, args) {
                    return false;
                }
            }
            Term::Await { .. } | Term::Yield { .. } if touched => return false,
            _ => {}
        }
        if let Some(w) = terminator_writes(&blk.term) {
            live.remove(&w);
        }
        live.extend(ends);
        for (si, st) in blk.stmts.iter().enumerate().rev() {
            let (reads, writes) = statement_effects(&st.kind);
            let after_live = live.iter().any(|l| region.contains(l) && Some(*l) != writes);
            let touched = after_live || reads.iter().any(in_region);
            if touched {
                if writes_a_key(&st.kind) {
                    return false;
                }
                let defines = defining.contains(&(bi, si));
                match &st.kind {
                    StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) => {
                        if (!defines || after_live) && !call_leaves(func, args) {
                            return false;
                        }
                    }
                    StmtKind::Assign(_, RValue::New { .. } | RValue::NapiCall(_) | RValue::NapiNew(_))
                    | StmtKind::Eval(RValue::New { .. } | RValue::NapiCall(_) | RValue::NapiNew(_)) => return false,
                    _ => {}
                }
            }
            if let Some(w) = writes {
                live.remove(&w);
            }
            live.extend(reads);
        }
    }
    true
}

/// Every local whose value a member of `group` was derived from, back to the
/// parameters: the objects and slots a load read off, and the arguments a
/// twin was handed at its roots.
fn ancestors(body: &Body, group: &HashSet<LocalId>, twins: &Twins) -> HashSet<LocalId> {
    let defs = defs(body);
    let mut out: HashSet<LocalId> = HashSet::default();
    let mut todo: Vec<LocalId> = group.iter().copied().collect();
    let mut seen: HashSet<LocalId> = HashSet::default();
    while let Some(l) = todo.pop() {
        if !seen.insert(l) {
            continue;
        }
        let mut push = |m: LocalId, out: &mut HashSet<LocalId>| {
            if !body.params.contains(&m) {
                out.insert(m);
            }
            todo.push(m);
        };
        for d in &defs[l as usize] {
            match d {
                Def::Rv(RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))))
                | Def::Rv(RValue::Load(Place::Local(m)))
                | Def::Rv(RValue::SumGet { value: Operand::Copy(Place::Local(m)), .. })
                | Def::Rv(RValue::SumRetag { value: Operand::Copy(Place::Local(m)), .. })
                | Def::Rv(RValue::Load(Place::Field { base: m, .. }))
                | Def::Rv(RValue::Load(Place::Index { base: m, .. })) => push(*m, &mut out),
                Def::Rv(RValue::Load(Place::Cell(slot))) => {
                    push(*slot, &mut out);
                    if let Some(map) = body.locals[*slot as usize].borrows {
                        push(map, &mut out);
                    }
                }
                Def::Call(func, args) => {
                    if let Some((_, held)) = twin_of(func, twins) {
                        for &r in &held.roots {
                            if let Some(Operand::Copy(Place::Local(a))) = args.get(r) {
                                push(*a, &mut out);
                            }
                        }
                    } else if let Callee::Runtime(_) = func {
                        // The slot a lookup answers points into its map.
                        for a in args.iter() {
                            if let Operand::Copy(Place::Local(a)) = a {
                                push(*a, &mut out);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// The calls that define a member of `group`, by block and statement.
fn defining_calls(body: &Body, group: &HashSet<LocalId>, twins: &Twins) -> HashSet<(usize, usize)> {
    let mut out = HashSet::default();
    for (bi, blk) in body.blocks.iter().enumerate() {
        for (si, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(l), RValue::Call { func, .. }) = &st.kind
                && group.contains(l)
                && twin_of(func, twins).is_some()
            {
                out.insert((bi, si));
            }
        }
        if let Term::Call { func, dest: Some(Place::Local(l)), .. } = &blk.term
            && group.contains(l)
            && twin_of(func, twins).is_some()
        {
            out.insert((bi, blk.stmts.len()));
        }
    }
    out
}

/// The answer's provenance, and the locals that carry it to the `return`,
/// where the body can answer at +0.
fn eligible(body: &Body, fx: &Effects, twins: &Twins) -> Option<(Held, HashSet<LocalId>)> {
    if body.is_entry
        || body.is_worker
        || body.is_teardown
        || body.is_async
        || body.is_generator
        || body.coroutine.is_some()
        || body.returns_bits
        || body.env_shape.is_some()
        || body.argc.is_some()
        || body.name.ends_with(".ctor")
        || body.name.ends_with(SUFFIX)
    {
        return None;
    }
    let ret = &body.ret.0;
    if !rc_managed(ret) || !super::runtime_counts(ret) {
        return None;
    }
    let seeds = returned(body)?;
    if seeds.is_empty() {
        return None;
    }
    let prov = provenance(body, fx, twins);
    let group = copies(body, seeds, true);
    let mut held = Held::default();
    for &l in &group {
        let d = &body.locals[l as usize];
        if d.boxed || d.cell || d.on_stack {
            return None;
        }
        match &prov[l as usize] {
            Prov::Held(h) => held.join(h),
            Prov::Absent => {}
            Prov::Unknown | Prov::Owned => return None,
        }
    }
    if held.roots.is_empty() {
        return None;
    }
    let retained = retained_locals(body, &group);
    if group.iter().any(|l| retained.contains(l)) {
        return None;
    }
    let mut region = ancestors(body, &group, twins);
    region.extend(group.iter().copied().filter(|l| !body.params.contains(l)));
    let defining = defining_calls(body, &region, twins);
    if !region_holds(body, &region, &HashSet::default(), &held.keys, fx, &defining) {
        return None;
    }
    held.roots.sort_unstable();
    Some((held, group))
}

/// Make the twins, to a fixed point.
///
/// A body answering what a twin answered is one of these itself once that
/// call is known to answer at +0. Each twin
/// is named in every direct call, its answer's locals are marked borrowed,
/// and a thunk under the old name answers with a reference of its own.
pub fn run(bodies: &mut Vec<Body>, fx: &Effects) -> Twins {
    let mut twins: Twins = HashMap::default();
    let mut groups: HashMap<String, HashSet<LocalId>> = HashMap::default();
    for _ in 0..8 {
        let mut found = false;
        for body in bodies.iter() {
            let name = body.name.trim_start_matches('@');
            if twins.contains_key(name) {
                continue;
            }
            if let Some((held, group)) = eligible(body, fx, &twins) {
                twins.insert(name.to_string(), held);
                groups.insert(name.to_string(), group);
                found = true;
            }
        }
        if !found {
            break;
        }
    }
    // A twin whose proof leaned on another body's being one was decided while
    // that body was still its old self, so the set is checked again against
    // itself as a whole until nothing leaves it.
    loop {
        let mut gone = Vec::new();
        for body in bodies.iter() {
            let name = body.name.trim_start_matches('@');
            if !twins.contains_key(name) {
                continue;
            }
            match eligible(body, fx, &twins) {
                Some((held, group)) if held == twins[name] => {
                    groups.insert(name.to_string(), group);
                }
                _ => gone.push(name.to_string()),
            }
        }
        if gone.is_empty() {
            break;
        }
        for g in gone {
            twins.remove(&g);
            groups.remove(&g);
        }
    }
    if twins.is_empty() {
        return twins;
    }
    for body in bodies.iter_mut() {
        rename_calls(body, &twins);
    }
    let mut thunks = Vec::new();
    for body in bodies.iter_mut() {
        let name = body.name.trim_start_matches('@').to_string();
        let Some(group) = groups.get(&name) else { continue };
        // A parameter among them is one the body never assigns, which
        // arrives borrowed by the calling convention already.
        for &l in group {
            body.locals[l as usize].borrowed = true;
        }
        thunks.push(specialise(body));
    }
    bodies.extend(thunks);
    twins
}

fn rename_calls(body: &mut Body, twins: &Twins) {
    let rename = |func: &mut Callee| {
        if let Callee::Static(name) = func {
            let bare = name.trim_start_matches('@');
            if !bare.ends_with(SUFFIX) && twins.contains_key(bare) {
                *name = format!("{bare}{SUFFIX}");
            }
        }
    };
    for blk in &mut body.blocks {
        for st in &mut blk.stmts {
            if let StmtKind::Assign(_, RValue::Call { func, .. }) | StmtKind::Eval(RValue::Call { func, .. }) = &mut st.kind {
                rename(func);
            }
        }
        // A call that answers into one of its own arguments releases the old
        // value where it returns, which a +0 answer would be released in
        // place of: those keep the thunk.
        if let Term::Call { func, args, dest, .. } = &mut blk.term {
            let into_arg = matches!(dest, Some(Place::Local(d))
                if args.iter().any(|a| matches!(a.place(), Some(Place::Local(x)) if x == d)));
            if !into_arg {
                rename(func);
            }
        }
    }
}

/// `body` becomes the twin and the thunk under its old name is what this
/// answers.
fn specialise(body: &mut Body) -> Body {
    let name = std::mem::take(&mut body.name);
    body.name = format!("{}{SUFFIX}", name.trim_start_matches('@'));
    let mut thunk = Body::new(name, body.ret.clone());
    let params: Vec<LocalId> = body
        .params
        .iter()
        .map(|&p| {
            let decl = &body.locals[p as usize];
            thunk.new_local(decl.ty.clone(), decl.repr, decl.name.clone())
        })
        .collect();
    thunk.params = params.clone();
    let answer = thunk.new_local(body.ret.0.clone(), body.ret.1, None);
    let entry = thunk.new_block();
    let done = thunk.new_block();
    thunk.blocks[entry as usize].term = Term::Call {
        func: Callee::Static(body.name.clone()),
        args: params.iter().map(|&p| Operand::Copy(Place::Local(p))).collect(),
        dest: Some(Place::Local(answer)),
        ret: done,
        unwind: None,
    };
    thunk.blocks[done as usize].term = Term::Return(Some(Operand::Copy(Place::Local(answer))));
    thunk
}

/// The caller's half of an answer at +0.
///
/// One whose arguments the frame holds, and whose provenance nothing writes
/// while it is live, is borrowed outright. Anything else is left counted, and `rewrite_block` takes its reference
/// where the call returns.
pub fn mark_answers(body: &mut Body, fx: &Effects, twins: &Twins) {
    if twins.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return;
    }
    let mut calls: Vec<(LocalId, Held, Vec<Operand>)> = Vec::new();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), RValue::Call { func, args }) = &st.kind
                && answers_borrowed(func)
                && let Some((_, held)) = twin_of(func, twins)
            {
                calls.push((*l, held.clone(), args.clone()));
            }
        }
        if let Term::Call { func, args, dest: Some(Place::Local(l)), .. } = &blk.term
            && answers_borrowed(func)
            && let Some((_, held)) = twin_of(func, twins)
        {
            calls.push((*l, held.clone(), args.clone()));
        }
    }
    if calls.is_empty() {
        return;
    }
    let written = written_locals(body);
    let defs_count = {
        let mut c = vec![0u32; body.locals.len()];
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Local(l), _) = &st.kind {
                    c[*l as usize] += 1;
                }
            }
            if let Some(l) = terminator_writes(&blk.term) {
                c[l as usize] += 1;
            }
        }
        c
    };
    let mut taken: HashSet<LocalId> = HashSet::default();
    // The counted locals a group keeps alive by borrowing them. One of them
    // turning into a borrow itself would leave the group held by something
    // whose own proof never saw it, and a group's member being one is the
    // same thing the other way round.
    let mut kept: HashSet<LocalId> = HashSet::default();
    let mut marked: Vec<(HashSet<LocalId>, Option<LocalId>)> = Vec::new();
    for (dest, held, args) in calls {
        let d = &body.locals[dest as usize];
        if d.borrowed || d.boxed || d.cell || d.on_stack || defs_count[dest as usize] != 1 || taken.contains(&dest)
            || !counted(body, dest)
        {
            continue;
        }
        // The frame has to hold every argument the answer was read off, for as
        // long as the answer is live: a parameter it never assigns, or one
        // counted local that the answer keeps alive by borrowing it.
        let mut roots: HashSet<LocalId> = HashSet::default();
        let mut keeps: Option<LocalId> = None;
        let mut ok = true;
        for &r in &held.roots {
            match args.get(r) {
                Some(Operand::Const(_)) => {}
                Some(Operand::Copy(Place::Local(a))) => {
                    let ad = &body.locals[*a as usize];
                    if ad.boxed || ad.cell || ad.on_stack {
                        ok = false;
                    } else if body.params.contains(a) && !written.contains(a) {
                        roots.insert(*a);
                    } else if !ad.borrowed && !taken.contains(a) && counted(body, *a) && keeps.is_none_or(|k| k == *a) {
                        keeps = Some(*a);
                        roots.insert(*a);
                    } else if rc_managed(&ad.ty) && super::runtime_counts(&ad.ty) {
                        ok = false;
                    }
                }
                _ => ok = false,
            }
        }
        if !ok {
            continue;
        }
        let mut seed = HashSet::default();
        seed.insert(dest);
        let group = copies(body, seed, false);
        let member = |l: &LocalId| {
            let d = &body.locals[*l as usize];
            !d.borrowed && !d.boxed && !d.cell && !d.on_stack && !body.params.contains(l) && counted(body, *l)
        };
        if group.iter().any(|l| taken.contains(l) || kept.contains(l) || !member(l)) {
            continue;
        }
        let retained = retained_locals(body, &group);
        if group.iter().any(|l| retained.contains(l)) {
            continue;
        }
        let defining = defining_calls(body, &group, twins);
        if !region_holds(body, &group, &roots, &held.keys, fx, &defining) {
            continue;
        }
        taken.extend(group.iter().copied());
        kept.extend(keeps);
        marked.push((group, keeps));
    }
    for (group, keeps) in marked {
        for l in group {
            body.locals[l as usize].borrowed = true;
            body.locals[l as usize].borrows = keeps;
        }
    }
}
