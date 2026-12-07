//! A generator run in place by the loop that made it.
//!
//! `for (const v of count(n))` builds a frame and a generator object, and each
//! turn is `ts_gen_next` calling the body through a pointer, the body's
//! `ts_gen_yield` finding the generator through thread-local state, and
//! `ts_gen_value` reading back what it handed over: four calls LLVM cannot see
//! through, for what C writes as one loop. Where the generator goes nowhere
//! but that loop, its body is copied into the loop's function instead. Each
//! `yield` stores its value and jumps into the loop's body, and the loop coming
//! round again jumps back to where that `yield` left off, through a switch on
//! which one it was. What is left is two loops LLVM can merge.
//!
//! Only where nothing can tell the difference. The body has no `try`, so a
//! `break` or a throw out of the loop, which closes the generator and would
//! run its `finally`, has nothing to run; the object is read by that loop and
//! nothing else; and the body reads its frame only for the arguments its
//! function was called with, which the copy is handed directly.
//!
//! This runs before the coroutine split and before counting, so the copy is
//! ordinary code to both: what the body holds across a `yield` is live across
//! the loop's body, and is released where it dies like anything else.

use rustc_hash::FxHashMap as HashMap;

use crate::mir::*;
use crate::ty::{Repr, Ty};

/// A generator function's ramp: the body it hands `ts_gen_new`, and the
/// parameters it packs into that body's frame, slot `i` holding parameter `i`.
struct Ramp {
    body: String,
    params: Vec<(Ty, Repr)>,
}

/// A generator body that may be copied into the loop that drives it.
struct Template {
    locals: Vec<LocalDecl>,
    blocks: Vec<Block>,
    frame: LocalId,
}

/// Where a loop drives a generator it made: the call to the ramp, which is a
/// statement or, where it may throw, the block's terminator.
struct Site {
    block: usize,
    stmt: Option<usize>,
    generator: LocalId,
    args: Vec<Operand>,
    ramp: String,
}

/// How big a body may be to be copied, and how much one function may grow by
/// the copies it takes: every site is a copy of the whole body.
const MAX_BLOCKS: usize = 256;
const MAX_GROWTH: usize = 2048;

pub fn run(bodies: &mut [Body]) {
    let ramps: HashMap<String, Ramp> =
        bodies.iter().filter_map(|b| Some((b.name.trim_start_matches('@').to_string(), ramp(b)?))).collect();
    if ramps.is_empty() {
        return;
    }
    let mut templates: HashMap<String, Template> = HashMap::default();
    for b in bodies.iter() {
        let name = b.name.trim_start_matches('@');
        if let Some(r) = ramps.values().find(|r| r.body == name)
            && let Some(t) = template(b, r.params.len())
        {
            templates.insert(name.to_string(), t);
        }
    }
    if templates.is_empty() {
        return;
    }
    for body in bodies.iter_mut() {
        let mut grown = 0;
        while let Some(site) = find_site(body, &ramps, &templates) {
            let ramp = &ramps[&site.ramp];
            let template = &templates[&ramp.body];
            grown += template.blocks.len();
            if grown > MAX_GROWTH {
                break;
            }
            fuse(body, site, template, ramp);
        }
    }
}

fn ramp(body: &Body) -> Option<Ramp> {
    if body.is_async || body.is_generator || body.coroutine.is_some() || body.self_class.is_some()
        || body.argc.is_some() || body.env_shape.is_some()
    {
        return None;
    }
    let mut at = ENTRY;
    let mut frame = None;
    let mut stored = Vec::new();
    let mut made = None;
    for _ in 0..8 {
        let block = &body.blocks[at as usize];
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Assign(Place::Local(_), RValue::Use(Operand::Const(Const::Undef))) => {}
                StmtKind::Assign(Place::Local(to), RValue::Use(Operand::Copy(Place::Local(from)) | Operand::Move(Place::Local(from))))
                    if made.as_ref().is_some_and(|(g, _)| g == from) =>
                {
                    if let Some((g, _)) = &mut made {
                        *g = *to;
                    }
                }
                StmtKind::Assign(Place::Local(l), RValue::Call { func: Callee::Runtime("ts_alloc"), .. })
                    if frame.is_none() =>
                {
                    frame = Some(*l);
                }
                StmtKind::Assign(
                    Place::Field { base, index, owner: FieldOwner::Frame(_) },
                    RValue::Use(Operand::Copy(Place::Local(p))),
                ) if Some(*base) == frame && body.params.get(*index as usize) == Some(p) => stored.push(*index),
                StmtKind::Assign(Place::Local(g), RValue::Call { func: Callee::Runtime("ts_gen_new"), args }) => {
                    let [Operand::Const(Const::FnRef(name)), Operand::Copy(Place::Local(fr)), ..] = args.as_slice()
                    else {
                        return None;
                    };
                    if Some(*fr) != frame || made.is_some() {
                        return None;
                    }
                    made = Some((*g, name.clone()));
                }
                _ => return None,
            }
        }
        match &block.term {
            Term::Goto(next) => at = *next,
            Term::Return(Some(Operand::Copy(Place::Local(r)) | Operand::Move(Place::Local(r)))) => {
                let (g, name) = made?;
                stored.sort_unstable();
                let whole = stored.iter().copied().eq(0..body.params.len() as u32);
                if *r != g || !whole {
                    return None;
                }
                let params = body.params.iter().map(|&p| (body.locals[p as usize].ty.clone(), body.locals[p as usize].repr)).collect();
                return Some(Ramp { body: name.trim_start_matches('@').to_string(), params });
            }
            _ => return None,
        }
    }
    None
}

/// The chain of empty blocks a jump goes through, and where it lands.
fn landing(body: &Body, mut at: BlockId) -> BlockId {
    for _ in 0..8 {
        let block = &body.blocks[at as usize];
        match &block.term {
            Term::Goto(next) if block.stmts.iter().all(|s| matches!(s.kind, StmtKind::StorageDead(_))) => at = *next,
            _ => break,
        }
    }
    at
}

fn template(body: &Body, arity: usize) -> Option<Template> {
    if !body.is_generator || body.is_async || body.coroutine.is_none() || body.self_class.is_some()
        || body.env_shape.is_some() || body.argc.is_some() || body.returns_bits || body.blocks.len() > MAX_BLOCKS
        || body.params.len() != 1
        || body.locals.iter().any(|l| l.borrows.is_some())
    {
        return None;
    }
    let frame = body.params[0];
    let mut pads = Vec::new();
    for block in &body.blocks {
        if block.catches {
            return None;
        }
        for stmt in &block.stmts {
            let rv = match &stmt.kind {
                StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => continue,
                StmtKind::Dup(_) | StmtKind::Drop(_) => return None,
            };
            if let RValue::Call { func: Callee::Runtime(name), .. } = rv
                && (name.starts_with("ts_gen_") || name.starts_with("ts_agen_"))
                && *name != "ts_gen_take_close"
            {
                return None;
            }
        }
        match &block.term {
            Term::Await { .. } | Term::Park | Term::Return(Some(_)) => return None,
            Term::Call { func: Callee::Runtime(name), .. }
                if name.starts_with("ts_gen_") || name.starts_with("ts_agen_") =>
            {
                return None;
            }
            Term::Call { unwind: Some(pad), .. } | Term::Throw { unwind: Some(pad), .. } => pads.push(*pad),
            _ => {}
        }
    }
    // A pad that does anything is a `finally`, which closing would have run.
    for pad in pads {
        let block = &body.blocks[pad as usize];
        if !block.stmts.is_empty() || !matches!(block.term, Term::Resume) {
            return None;
        }
    }
    // Asked after every `yield` whether the loop broke off; the answer here is
    // always no, which is only the same program where the yes arm was nothing
    // but the return.
    for block in &body.blocks {
        for (i, stmt) in block.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(asked), RValue::Call { func: Callee::Runtime("ts_gen_take_close"), .. }) =
                &stmt.kind
            else {
                continue;
            };
            let Term::If { cond: Operand::Copy(Place::Local(c)), then, .. } = &block.term else { return None };
            let rest = &block.stmts[i + 1..];
            if c != asked || !rest.iter().all(|s| matches!(s.kind, StmtKind::StorageDead(_))) {
                return None;
            }
            let end = landing(body, *then);
            let end = &body.blocks[end as usize];
            if !matches!(end.term, Term::Return(None)) || !end.stmts.iter().all(|s| matches!(s.kind, StmtKind::StorageDead(_))) {
                return None;
            }
        }
    }
    // The frame is read for arguments and for nothing else.
    let mut blocks = body.blocks.clone();
    for block in &mut blocks {
        for stmt in &mut block.stmts {
            if let StmtKind::Assign(Place::Local(_), rv) = &mut stmt.kind
                && argument_read(rv, frame, arity).is_some()
            {
                *rv = RValue::Use(Operand::Const(Const::Undef));
            }
        }
    }
    let mut named = false;
    for block in &mut blocks {
        places(block, &mut |p| named |= place_names(p, frame));
    }
    if named {
        return None;
    }
    Some(Template { locals: body.locals.clone(), blocks: body.blocks.clone(), frame })
}

/// Which argument a read of the frame is, where that is all it is.
fn argument_read(rv: &RValue, frame: LocalId, arity: usize) -> Option<usize> {
    let (RValue::Use(Operand::Copy(Place::Field { base, index, owner: FieldOwner::Frame(_) }))
    | RValue::Load(Place::Field { base, index, owner: FieldOwner::Frame(_) })) = rv
    else {
        return None;
    };
    (*base == frame && (*index as usize) < arity).then_some(*index as usize)
}

fn find_site(body: &Body, ramps: &HashMap<String, Ramp>, templates: &HashMap<String, Template>) -> Option<Site> {
    for (b, block) in body.blocks.iter().enumerate() {
        let stmts = block.stmts.iter().enumerate().filter_map(|(s, stmt)| match &stmt.kind {
            StmtKind::Assign(Place::Local(g), RValue::Call { func: Callee::Static(name), args }) => Some((Some(s), *g, name, args)),
            _ => None,
        });
        let term = match &block.term {
            Term::Call { func: Callee::Static(name), args, dest: Some(Place::Local(g)), .. } => Some((None, *g, name, args)),
            _ => None,
        };
        for (s, g, name, args) in stmts.chain(term) {
            let Some(ramp) = ramps.get(name.trim_start_matches('@')) else { continue };
            if !templates.contains_key(&ramp.body) || body.name.trim_start_matches('@') == ramp.body {
                continue;
            }
            if args.len() == ramp.params.len() && driven_only(body, g, (b, s)) {
                let ramp = name.trim_start_matches('@').to_string();
                return Some(Site { block: b, stmt: s, generator: g, args: args.clone(), ramp });
            }
        }
    }
    None
}

fn is_generator(o: &Operand, g: LocalId) -> bool {
    matches!(o, Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if *l == g)
}

/// The generator is made once, stepped by one loop, read and closed by it,
/// and appears nowhere else.
fn driven_only(body: &Body, g: LocalId, made: (usize, Option<usize>)) -> bool {
    let mut steps = 0;
    for (b, block) in body.blocks.iter().enumerate() {
        for (s, stmt) in block.stmts.iter().enumerate() {
            let allowed = match &stmt.kind {
                _ if (b, Some(s)) == made => true,
                StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Const(Const::Undef))) if *l == g => true,
                StmtKind::Assign(Place::Local(_), RValue::Call { func: Callee::Runtime("ts_gen_value"), args })
                | StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_gen_close"), args })
                    if args.len() == 1 && is_generator(&args[0], g) =>
                {
                    true
                }
                _ => false,
            };
            if !allowed && mentions(stmt, g) {
                return false;
            }
        }
        match &block.term {
            Term::Call { func: Callee::Runtime("ts_gen_next"), args, dest: Some(Place::Local(_)), .. }
                if args.len() == 1 && is_generator(&args[0], g) =>
            {
                steps += 1;
            }
            Term::Call { func: Callee::Runtime("ts_gen_close"), args, dest: None, .. }
                if args.len() == 1 && is_generator(&args[0], g) => {}
            _ if (b, None) == made => {}
            term => {
                let mut probe = Block { stmts: Vec::new(), term: term.clone(), span: block.span, catches: false, unlikely: false };
                let mut seen = false;
                places(&mut probe, &mut |p| seen |= place_names(p, g));
                if seen {
                    return false;
                }
            }
        }
    }
    steps == 1
}

fn place_names(p: &Place, l: LocalId) -> bool {
    matches!(p, Place::Local(x) | Place::Cell(x) | Place::Field { base: x, .. } | Place::Index { base: x, .. } if *x == l)
}

fn mentions(stmt: &Stmt, l: LocalId) -> bool {
    let mut probe = Block { stmts: vec![stmt.clone()], term: Term::Unreachable, span: stmt.span, catches: false, unlikely: false };
    let mut seen = false;
    places(&mut probe, &mut |p| seen |= place_names(p, l));
    seen
}

fn fuse(body: &mut Body, site: Site, template: &Template, ramp: &Ramp) {
    let span = match site.stmt {
        Some(s) => body.blocks[site.block].stmts[s].span,
        None => body.blocks[site.block].span,
    };
    let g = site.generator;

    // The step, and where its answer and its throw go.
    let (head, flag, answered, unwind) = body
        .blocks
        .iter()
        .enumerate()
        .find_map(|(b, block)| match &block.term {
            Term::Call { func: Callee::Runtime("ts_gen_next"), args, dest: Some(Place::Local(flag)), ret, unwind }
                if is_generator(&args[0], g) =>
            {
                Some((b, *flag, *ret, *unwind))
            }
            _ => None,
        })
        .expect("a driven generator is stepped");

    let locals = body.locals.len() as LocalId;
    body.locals.extend(template.locals.iter().cloned());
    let state = body.new_temp(Ty::Num, Repr::Int);
    let bits = body.new_temp(Ty::Num, Repr::Int);
    let arguments: Vec<LocalId> = ramp.params.iter().map(|(t, r)| body.new_temp(t.clone(), *r)).collect();

    let dispatch = body.blocks.len() as BlockId;
    let unreachable = dispatch + 1;
    let blocks = dispatch + 2;
    let mut arms = vec![(Const::Int(0), ENTRY + blocks)];

    // Made: the arguments kept, and the state at the start.
    let mut made = vec![Stmt::new(StmtKind::Assign(Place::Local(state), RValue::Use(Operand::Const(Const::Int(0)))), span)];
    for (&a, arg) in arguments.iter().zip(site.args) {
        made.push(Stmt::new(StmtKind::Assign(Place::Local(a), RValue::Use(arg)), span));
    }
    match site.stmt {
        Some(s) => {
            body.blocks[site.block].stmts.splice(s..=s, made);
        }
        None => {
            let Term::Call { ret, .. } = body.blocks[site.block].term else { unreachable!("a site's call") };
            body.blocks[site.block].stmts.extend(made);
            body.blocks[site.block].term = Term::Goto(ret);
        }
    }

    // The loop's own reads of the generator.
    for block in &mut body.blocks {
        block.stmts.retain(|s| {
            !matches!(&s.kind, StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_gen_close"), args }) if is_generator(&args[0], g))
        });
        for stmt in &mut block.stmts {
            if let StmtKind::Assign(_, rv @ RValue::Call { func: Callee::Runtime("ts_gen_value"), .. }) = &mut stmt.kind
                && let RValue::Call { args, .. } = rv
                && is_generator(&args[0], g)
            {
                *rv = RValue::Use(Operand::Copy(Place::Local(bits)));
            }
        }
        if let Term::Call { func: Callee::Runtime("ts_gen_close"), args, ret, .. } = &block.term
            && is_generator(&args[0], g)
        {
            block.term = Term::Goto(*ret);
        }
    }
    body.blocks[head].term = Term::Goto(dispatch);
    body.blocks.push(Block { stmts: Vec::new(), term: Term::Unreachable, span, catches: false, unlikely: false });
    body.blocks.push(Block { stmts: Vec::new(), term: Term::Unreachable, span, catches: false, unlikely: false });

    let frame = template.frame + locals;
    let set = |place: LocalId, value: Const, span| Stmt::new(StmtKind::Assign(Place::Local(place), RValue::Use(Operand::Const(value))), span);
    for original in &template.blocks {
        let mut block = original.clone();
        places(&mut block, &mut |p| match p {
            Place::Local(l) | Place::Cell(l) | Place::Field { base: l, .. } | Place::Index { base: l, .. } => *l += locals,
            Place::Global(_) => {}
        });
        for stmt in &mut block.stmts {
            match &mut stmt.kind {
                StmtKind::Assign(Place::Local(_), rv) => {
                    if let Some(i) = argument_read(rv, frame, arguments.len()) {
                        *rv = RValue::Use(Operand::Copy(Place::Local(arguments[i])));
                    } else if let RValue::Call { func: Callee::Runtime("ts_gen_take_close"), .. } = rv {
                        *rv = RValue::Use(Operand::Const(Const::Bool(false)));
                    }
                }
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => *l += locals,
                _ => {}
            }
        }
        let shift = |b: &mut BlockId| *b += blocks;
        let pad = |to: &mut Option<BlockId>| {
            // Every pad the body had is an empty rethrow, which the loop's
            // own edge is where the generator's throw arrived before.
            *to = unwind;
        };
        match &mut block.term {
            Term::Goto(b) => shift(b),
            Term::If { then, else_, .. } => {
                shift(then);
                shift(else_);
            }
            Term::Switch { arms, default, .. } => {
                for (_, b) in arms {
                    shift(b);
                }
                shift(default);
            }
            Term::Call { ret, unwind: to, .. } => {
                shift(ret);
                pad(to);
            }
            Term::Throw { unwind: to, .. } => pad(to),
            Term::Yield { value, ret } => {
                let k = arms.len() as i64;
                arms.push((Const::Int(k), *ret + blocks));
                let counted = value.local().is_some_and(|l| crate::own::table::runtime_counts(&body.locals[l as usize].ty));
                let span = block.span;
                if counted {
                    block.stmts.push(Stmt::new(StmtKind::Dup(value.clone()), span));
                }
                block.stmts.push(Stmt::new(StmtKind::Assign(Place::Local(bits), RValue::ToBits(value.clone())), span));
                block.stmts.push(set(state, Const::Int(k), span));
                block.stmts.push(set(flag, Const::Bool(true), span));
                block.term = Term::Goto(answered);
            }
            Term::Return(_) => {
                let span = block.span;
                block.stmts.push(set(flag, Const::Bool(false), span));
                block.term = Term::Goto(answered);
            }
            Term::Resume => block.term = Term::Unreachable,
            Term::Unreachable => {}
            Term::Await { .. } | Term::Park => unreachable!("a template has no suspension but its yields"),
        }
        body.blocks.push(block);
    }
    body.blocks[dispatch as usize].term =
        Term::Switch { scrutinee: Operand::Copy(Place::Local(state)), arms, default: unreachable };
}

/// Every place a block names, handed to `visit` to read or renumber. The
/// matches are exhaustive, so a form added to the representation is a
/// compile error here rather than a place a copy forgets to renumber.
fn places(block: &mut Block, visit: &mut impl FnMut(&mut Place)) {
    for stmt in &mut block.stmts {
        match &mut stmt.kind {
            StmtKind::Assign(place, rv) => {
                place_in(place, visit);
                rvalue(rv, visit);
            }
            StmtKind::Eval(rv) => rvalue(rv, visit),
            StmtKind::Dup(o) | StmtKind::Drop(o) => operand(o, visit),
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
        }
    }
    match &mut block.term {
        Term::Goto(_) | Term::Park | Term::Resume | Term::Unreachable => {}
        Term::If { cond, .. } => operand(cond, visit),
        Term::Switch { scrutinee, .. } => operand(scrutinee, visit),
        Term::Call { func, args, dest, .. } => {
            callee(func, visit);
            for a in args {
                operand(a, visit);
            }
            if let Some(d) = dest {
                place_in(d, visit);
            }
        }
        Term::Await { promise, dest, .. } => {
            operand(promise, visit);
            if let Some(d) = dest {
                place_in(d, visit);
            }
        }
        Term::Return(value) => {
            if let Some(v) = value {
                operand(v, visit);
            }
        }
        Term::Yield { value, .. } | Term::Throw { value, .. } => operand(value, visit),
    }
}

fn place_in(p: &mut Place, visit: &mut impl FnMut(&mut Place)) {
    if let Place::Index { index, .. } = p {
        operand(index, visit);
    }
    visit(p);
}

fn operand(o: &mut Operand, visit: &mut impl FnMut(&mut Place)) {
    if let Operand::Copy(p) | Operand::Move(p) = o {
        place_in(p, visit);
    }
}

fn operands<'o>(os: impl IntoIterator<Item = &'o mut Operand>, visit: &mut impl FnMut(&mut Place)) {
    for o in os {
        operand(o, visit);
    }
}

fn callee(func: &mut Callee, visit: &mut impl FnMut(&mut Place)) {
    match func {
        Callee::Virtual { recv: o, .. }
        | Callee::Closure(o)
        | Callee::Bound { witness: o, .. }
        | Callee::Lambda { closure: o, .. }
        | Callee::Foreign { ptr: o, .. } => operand(o, visit),
        Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => {}
    }
}

fn rvalue(rv: &mut RValue, visit: &mut impl FnMut(&mut Place)) {
    match rv {
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Cast { val: o, .. }
        | RValue::Len(o)
        | RValue::Member { of: o, .. }
        | RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _)
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::SumNew { value: o, .. }
        | RValue::SumTag(o)
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::IfaceNew { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::Recast { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::SumGet { value: o, .. }
        | RValue::SumRetag { value: o, .. } => operand(o, visit),
        RValue::Binary(_, a, b) => {
            operand(a, visit);
            operand(b, visit);
        }
        RValue::Integer { args, .. }
        | RValue::New { args, .. }
        | RValue::Array { items: args, .. }
        | RValue::Closure { env: args, .. }
        | RValue::ConcatN(args)
        | RValue::AppendN(args) => operands(args, visit),
        RValue::Tuple { items, length, .. } => {
            operands(items, visit);
            operand(length, visit);
        }
        RValue::Object { fields, spread, .. } => {
            operands(fields, visit);
            operands(spread.iter_mut().map(|(o, _)| o), visit);
        }
        RValue::Load(p) => place_in(p, visit),
        RValue::Call { func, args } => {
            callee(func, visit);
            operands(args, visit);
        }
        RValue::NapiFrom(b) => {
            operand(&mut b.0, visit);
            operand(&mut b.3, visit);
        }
        RValue::NapiInto(b) => operand(&mut b.0, visit),
        RValue::NapiCall(b) => {
            operand(&mut b.0, visit);
            operand(&mut b.1, visit);
            operands(&mut b.2, visit);
            operand(&mut b.3, visit);
        }
        RValue::NapiNew(b) => {
            operand(&mut b.0, visit);
            operands(&mut b.1, visit);
            operand(&mut b.2, visit);
        }
        RValue::NativeNew { .. } | RValue::FfiPool(_) | RValue::NapiExports(_) => {}
    }
}
