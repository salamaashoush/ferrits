//! Objects that never leave a body's locals, kept as one local per field.
//!
//! A record a body builds, reads the fields of and drops, without handing it
//! to anything, is a few numbers that happen to have an address. LLVM's SROA
//! takes such an object apart only while nothing takes its address, and a
//! counted heap block always has one. So this does it on the MIR, after
//! inlining has brought the callee that built the record next to the caller
//! that reads it: `s = add(s, scale(p, 0.5))` in a loop is two records an
//! iteration, and afterwards none.
//!
//! The locals one copy chain connects are one group, which is one object as
//! far as anything can tell, so its fields are one set of locals. A group may
//! be built more than once, in a loop or on two paths, because a new object
//! written into the same locals is only wrong where another member of the
//! group still names the old one; so at every allocation no other member may
//! be live. Every other use of a member must be a read or a write of one of
//! its fields: one handed to a call, stored, returned, captured or compared
//! names the object itself, and the group stays an object.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::Analysis;
use crate::mir::*;
use crate::ty::{Repr, Ty};

/// A record's layout and the type and representation of each field.
type Layout = (FieldOwner, Vec<(Ty, Repr)>);

/// Precomputed set of shapes and classes that appear in any discriminated union.
pub struct UnionMembers<'a> {
    shapes: HashSet<u32>,
    classes: HashSet<&'a str>,
}

impl<'a> UnionMembers<'a> {
    pub fn new(a: &'a Analysis) -> Self {
        let mut shapes = HashSet::default();
        let mut classes = HashSet::default();
        for u in &a.unions {
            for (_, m) in &u.members {
                match m {
                    FieldOwner::Shape(i) => { shapes.insert(*i); }
                    FieldOwner::Class(c) => { classes.insert(c.as_str()); }
                    _ => {}
                }
            }
        }
        Self { shapes, classes }
    }
}

/// The layout a record of this type is, where its fields are plain values
/// and nothing about the layout is its own beyond them.
fn plain_layout(a: &Analysis, unions: &UnionMembers<'_>, ty: &Ty) -> Option<Layout> {
    let plain = |fs: &[crate::infer::Field]| {
        fs.iter().all(|f| !f.optional && !crate::own::table::runtime_counts(&f.ty) && !matches!(f.ty.inner(), Ty::Unknown))
    };
    match ty {
        Ty::Shape(i) => {
            let sh = a.shapes.get(*i as usize)?;
            let simple = plain(&sh.fields)
                && !sh.open
                && sh.key_orders.len() <= 1
                && crate::infer::shape_presence_words(a, *i) == 0
                && !a.widened_layout(*i)
                && !unions.shapes.contains(i);
            simple.then(|| (FieldOwner::Shape(*i), sh.fields.iter().map(|f| (f.ty.clone(), f.repr)).collect()))
        }
        Ty::Class(c) => {
            let info = a.classes.get(c)?;
            let simple = info.base.is_none() && !info.polymorphic && info.presence_words == 0 && !info.open && plain(&info.fields)
                && !unions.classes.contains(c.as_str());
            simple.then(|| (FieldOwner::Class(c.clone()), info.fields.iter().map(|f| (f.ty.clone(), f.repr)).collect()))
        }
        _ => None,
    }
}

fn find(groups: &mut [usize], mut l: usize) -> usize {
    while groups[l] != l {
        groups[l] = groups[groups[l]];
        l = groups[l];
    }
    l
}

fn copy_of(rv: &RValue) -> Option<LocalId> {
    match rv {
        RValue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) | RValue::Load(Place::Local(l)) => Some(*l),
        _ => None,
    }
}

/// An allocation of the whole layout, every field given.
fn builds(rv: &RValue, owner: &FieldOwner, fields: usize) -> bool {
    match (rv, owner) {
        (RValue::Object { shape, fields: given, spread, .. }, FieldOwner::Shape(i)) => {
            shape == i && given.len() == fields && spread.is_empty()
        }
        (RValue::New { class, args, ctor: false, .. }, FieldOwner::Class(c)) => class == c && args.is_empty(),
        _ => false,
    }
}

/// Every local an operand names, through a field or not.
fn operand_locals(o: &Operand, out: &mut Vec<LocalId>) {
    if let Some(p) = o.place() {
        place_locals(p, out);
    }
}

fn place_locals(p: &Place, out: &mut Vec<LocalId>) {
    match p {
        Place::Local(l) | Place::Cell(l) | Place::Field { base: l, .. } => out.push(*l),
        Place::Index { base, index } => {
            out.push(*base);
            operand_locals(index, out);
        }
        Place::Global(_) => {}
    }
}

fn rvalue_locals(rv: &RValue, out: &mut Vec<LocalId>) {
    let mut rv = rv.clone();
    rvalue_operands_mut(&mut rv, &mut |o: &mut Operand| operand_locals(o, out));
    if let RValue::Load(p) = &rv {
        place_locals(p, out);
    }
}

fn term_locals(t: &Term, out: &mut Vec<LocalId>) {
    let mut t = t.clone();
    term_operands(&mut t, &mut |o: &mut Operand| operand_locals(o, out));
    if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &t
        && !matches!(p, Place::Local(_))
    {
        place_locals(p, out);
    }
}

pub fn run(body: &mut Body, a: &Analysis) {
    if body.is_async || body.is_generator || body.coroutine.is_some() {
        return;
    }
    if !body.locals.iter().any(|d| matches!(d.ty, Ty::Shape(_) | Ty::Class(_))) {
        return;
    }
    let unions = UnionMembers::new(a);
    run_with(body, a, &unions);
}

pub fn run_with(body: &mut Body, a: &Analysis, unions: &UnionMembers<'_>) {
    if body.is_async || body.is_generator || body.coroutine.is_some() {
        return;
    }
    if !body.locals.iter().any(|d| matches!(d.ty, Ty::Shape(_) | Ty::Class(_))) {
        return;
    }
    let n = body.locals.len();
    let layout: Vec<Option<Layout>> = body
        .locals
        .iter()
        .enumerate()
        .map(|(l, d)| {
            let own = matches!(d.ty, Ty::Shape(_) | Ty::Class(_))
                && !d.boxed
                && !d.cell
                && d.borrows.is_none()
                && !body.params.contains(&(l as LocalId));
            if own { plain_layout(a, unions, &d.ty) } else { None }
        })
        .collect();
    if layout.iter().all(Option::is_none) {
        return;
    }
    let mut groups: Vec<usize> = (0..n).collect();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(to), rv) = &st.kind
                && let Some(from) = copy_of(rv)
                && layout[*to as usize].is_some()
                && body.locals[*to as usize].ty == body.locals[from as usize].ty
            {
                let (x, y) = (find(&mut groups, *to as usize), find(&mut groups, from as usize));
                groups[x] = y;
            }
        }
    }
    let group: Vec<usize> = (0..n).map(|l| find(&mut groups, l)).collect();
    let mut valid: Vec<bool> = (0..n).map(|l| layout[l].is_some()).collect();
    for l in 0..n {
        if layout[l].is_none() {
            valid[group[l]] = false;
        }
    }
    for l in uninitialised_reads(body) {
        valid[group[l as usize]] = false;
    }
    let owner_of = |g: usize| layout[g].as_ref().map(|(o, f)| (o.clone(), f.len()));
    let mut built = vec![false; n];

    // Every occurrence of a member: a field read or write of its own layout,
    // a copy inside the group, or an allocation of the whole layout into it.
    let field_ok = |p: &Place, valid: &mut Vec<bool>| {
        if let Place::Field { base, index, owner } = p {
            let g = group[*base as usize];
            if !owner_of(g).is_some_and(|(o, len)| o == *owner && (*index as usize) < len) {
                valid[g] = false;
            }
            true
        } else {
            false
        }
    };
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(Place::Local(l), rv) if layout[*l as usize].is_some() => {
                    let g = group[*l as usize];
                    if let Some(from) = copy_of(rv)
                        && group[from as usize] == g
                    {
                        continue;
                    }
                    let (owner, len) = owner_of(*l as usize).expect("a member's layout");
                    if builds(rv, &owner, len) {
                        built[g] = true;
                        let mut rv = rv.clone();
                        rvalue_operands_mut(&mut rv, &mut |o: &mut Operand| {
                            if let Some(p) = o.place()
                                && !field_ok(p, &mut valid)
                            {
                                let mut ls = Vec::new();
                                place_locals(p, &mut ls);
                                for x in ls {
                                    valid[group[x as usize]] = false;
                                }
                            }
                        });
                    } else {
                        valid[g] = false;
                        let mut ls = Vec::new();
                        rvalue_locals(rv, &mut ls);
                        for x in ls {
                            valid[group[x as usize]] = false;
                        }
                    }
                }
                StmtKind::Assign(place, rv) => {
                    if !field_ok(place, &mut valid) {
                        let mut ls = Vec::new();
                        place_locals(place, &mut ls);
                        for x in ls {
                            valid[group[x as usize]] = false;
                        }
                    }
                    if let RValue::Load(p) = rv
                        && field_ok(p, &mut valid)
                    {
                        continue;
                    }
                    let mut rv = rv.clone();
                    rvalue_operands_mut(&mut rv, &mut |o: &mut Operand| {
                        if let Some(p) = o.place()
                            && !field_ok(p, &mut valid)
                        {
                            let mut ls = Vec::new();
                            place_locals(p, &mut ls);
                            for x in ls {
                                valid[group[x as usize]] = false;
                            }
                        }
                    });
                }
                StmtKind::Eval(rv) => {
                    let mut ls = Vec::new();
                    rvalue_locals(rv, &mut ls);
                    for x in ls {
                        valid[group[x as usize]] = false;
                    }
                }
                StmtKind::Dup(o) | StmtKind::Drop(o) => {
                    if let Some(l) = o.local() {
                        valid[group[l as usize]] = false;
                    }
                }
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            }
        }
        let mut ls = Vec::new();
        term_locals(&blk.term, &mut ls);
        if let Term::Call { dest: Some(Place::Local(l)), .. } | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term {
            ls.push(*l);
        }
        for x in ls {
            valid[group[x as usize]] = false;
        }
    }
    for g in 0..n {
        if !built[g] {
            valid[g] = false;
        }
    }
    if !(0..n).any(|g| valid[g]) {
        return;
    }

    // At every allocation into a group no other member is live: the old
    // object's fields are about to be the new one's.
    let member: Vec<bool> = (0..n).map(|l| valid[group[l]]).collect();
    let members = |l: LocalId| member.get(l as usize).copied().unwrap_or(false);
    let live = live_members(body, &members);
    for (b, blk) in body.blocks.iter().enumerate() {
        let mut cur: HashSet<LocalId> = live[b].clone();
        let mut ls = Vec::new();
        term_locals(&blk.term, &mut ls);
        cur.extend(ls.into_iter().filter(|l| members(*l)));
        for st in blk.stmts.iter().rev() {
            let (reads, write) = effects(&st.kind);
            if let Some(w) = write {
                if members(w)
                    && let StmtKind::Assign(_, rv) = &st.kind
                    && copy_of(rv).is_none()
                    && cur.iter().any(|m| *m != w && group[*m as usize] == group[w as usize])
                {
                    valid[group[w as usize]] = false;
                }
                cur.remove(&w);
            }
            cur.extend(reads.into_iter().filter(|l| members(*l)));
        }
    }
    if !(0..n).any(|g| valid[g]) {
        return;
    }

    // The fields as locals, and every occurrence rewritten.
    let before = (body.locals.clone(), body.blocks.clone());
    let mut fields: HashMap<usize, Vec<LocalId>> = HashMap::default();
    for g in 0..n {
        if !valid[g] {
            continue;
        }
        let (_, tys) = layout[g].clone().expect("a member's layout");
        let ls = tys.into_iter().map(|(ty, repr)| body.new_local(ty, repr, None)).collect();
        fields.insert(g, ls);
    }
    let field_local = |p: &Place| -> Option<LocalId> {
        let Place::Field { base, index, .. } = p else { return None };
        fields.get(&group[*base as usize]).and_then(|f| f.get(*index as usize)).copied()
    };
    let swap = |o: &mut Operand| {
        if let Some(p) = o.place()
            && let Some(l) = field_local(p)
        {
            *o = Operand::Copy(Place::Local(l));
        }
    };
    let count = n;
    let mut temps: Vec<(Ty, Repr)> = Vec::new();
    for blk in &mut body.blocks {
        let stmts = std::mem::take(&mut blk.stmts);
        let mut out = Vec::with_capacity(stmts.len());
        for mut st in stmts {
            let span = st.span;
            match &mut st.kind {
                StmtKind::Assign(Place::Local(l), rv) if (*l as usize) < count && fields.contains_key(&group[*l as usize]) => {
                    let g = group[*l as usize];
                    if copy_of(rv).is_some() {
                        st.kind = StmtKind::StorageLive(*l);
                        out.push(st);
                        continue;
                    }
                    // Every field's value first, then the fields: a value may
                    // read a field of the object being replaced.
                    let given: Vec<Operand> = match rv {
                        RValue::Object { fields: given, .. } => given.clone(),
                        _ => Vec::new(),
                    };
                    let mut staged = Vec::new();
                    for mut o in given {
                        swap(&mut o);
                        staged.push(o);
                    }
                    let targets = fields[&g].clone();
                    let mut held = Vec::new();
                    for (k, o) in staged.into_iter().enumerate() {
                        let t = count + fields.values().map(Vec::len).sum::<usize>() + temps.len();
                        let (ty, repr) = layout[g].as_ref().expect("a member's layout").1[k].clone();
                        temps.push((ty, repr));
                        out.push(Stmt::new(StmtKind::Assign(Place::Local(t as LocalId), RValue::Use(o)), span));
                        held.push(t as LocalId);
                    }
                    for (k, t) in held.into_iter().enumerate() {
                        out.push(Stmt::new(
                            StmtKind::Assign(Place::Local(targets[k]), RValue::Use(Operand::Copy(Place::Local(t)))),
                            span,
                        ));
                    }
                    st.kind = StmtKind::StorageLive(*l);
                    out.push(st);
                    continue;
                }
                StmtKind::Assign(place, rv) => {
                    if let Some(l) = field_local(place) {
                        *place = Place::Local(l);
                    }
                    if let RValue::Load(p) = rv
                        && let Some(l) = field_local(p)
                    {
                        *rv = RValue::Use(Operand::Copy(Place::Local(l)));
                    }
                    rvalue_operands_mut(rv, &mut |o: &mut Operand| swap(o));
                }
                _ => {}
            }
            out.push(st);
        }
        blk.stmts = out;
        term_operands(&mut blk.term, &mut |o: &mut Operand| swap(o));
    }
    for (ty, repr) in temps {
        body.new_local(ty, repr, None);
    }
    // A field read before anything wrote it read the object's zeroed block
    // before; as a local it would read nothing, so that body keeps its object.
    if uninitialised_reads(body).iter().any(|l| *l as usize >= count) {
        (body.locals, body.blocks) = before;
    }
}

/// Every operand a terminator reads.
fn term_operands(t: &mut Term, f: &mut impl FnMut(&mut Operand)) {
    match t {
        Term::If { cond, .. } => f(cond),
        Term::Switch { scrutinee, .. } => f(scrutinee),
        Term::Call { func, args, .. } => {
            for a in args {
                f(a);
            }
            match func {
                Callee::Virtual { recv: o, .. }
                | Callee::Closure(o)
                | Callee::Foreign { ptr: o, .. }
                | Callee::Bound { witness: o, .. }
                | Callee::Lambda { closure: o, .. } => f(o),
                Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => {}
            }
        }
        Term::Await { promise, .. } => f(promise),
        Term::Yield { value, .. } => f(value),
        Term::Return(Some(o)) | Term::Throw { value: o, .. } => f(o),
        Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => {}
    }
}

/// What a statement reads and the local it writes, where a field's base is
/// read like any other local.
fn effects(k: &StmtKind) -> (Vec<LocalId>, Option<LocalId>) {
    let mut reads = Vec::new();
    let mut write = None;
    match k {
        StmtKind::Assign(place, rv) => {
            match place {
                Place::Local(l) => write = Some(*l),
                p => place_locals(p, &mut reads),
            }
            rvalue_locals(rv, &mut reads);
        }
        StmtKind::Eval(rv) => rvalue_locals(rv, &mut reads),
        StmtKind::Dup(o) | StmtKind::Drop(o) => operand_locals(o, &mut reads),
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
    }
    (reads, write)
}

/// Which members are live on the way out of each block.
fn live_members(body: &Body, members: &impl Fn(LocalId) -> bool) -> Vec<HashSet<LocalId>> {
    let nb = body.blocks.len();
    let mut live_in: Vec<HashSet<LocalId>> = vec![HashSet::default(); nb];
    let mut live_out: Vec<HashSet<LocalId>> = vec![HashSet::default(); nb];
    let mut order = body.rpo();
    order.reverse();
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let mut out: HashSet<LocalId> = HashSet::default();
            for s in body.successors(b) {
                out.extend(live_in[s as usize].iter().copied());
            }
            let blk = &body.blocks[b as usize];
            let mut cur = out.clone();
            if let Term::Call { dest: Some(Place::Local(l)), .. } | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term {
                cur.remove(l);
            }
            let mut ls = Vec::new();
            term_locals(&blk.term, &mut ls);
            cur.extend(ls.into_iter().filter(|l| members(*l)));
            for st in blk.stmts.iter().rev() {
                let (reads, write) = effects(&st.kind);
                if let Some(w) = write {
                    cur.remove(&w);
                }
                cur.extend(reads.into_iter().filter(|l| members(*l)));
            }
            if cur != live_in[b as usize] || out != live_out[b as usize] {
                live_in[b as usize] = cur;
                live_out[b as usize] = out;
                changed = true;
            }
        }
    }
    live_out
}
