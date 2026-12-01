//! Turning a call through a closure into a direct call.
//!
//! `a.map((x) => x * 2)` builds a closure and then calls it through the code
//! pointer inside it, once per element. LLVM cannot see through that: the
//! indirect call survives `-O3`, the lambda never inlines, and a loop that
//! would otherwise vectorise cannot.
//!
//! It is also unnecessary. The builder emitted `RValue::Closure { func, .. }`
//! naming the function a few statements earlier, and the value reaches the call
//! through a chain of copies. Following that chain to a fixed point recovers
//! the name, and the call becomes direct. The environment still comes out of
//! the object, because the closure may have travelled, but a direct call
//! inlines and an inlined environment load folds away.
//!
//! The analysis is deliberately simple: a local holds a known lambda when every
//! assignment to it is either that lambda or a copy of a local that does. One
//! assignment from anywhere else and the local is unknown, which is the safe
//! answer.


use rustc_hash::FxHashMap as HashMap;
use crate::mir::*;
use crate::ty::{Repr, Ty};

/// How many lambdas of one type a call is tested against before it falls
/// back to the indirect call: few enough that the tests cost less than the
/// call they avoid, and enough for a type a handful of lambdas share.
const MAX_TARGETS: usize = 3;

/// The lambdas each function type's closures are made from, where there are
/// few enough of them to test for, in the order the program first makes them.
pub fn targets(bodies: &[Body]) -> HashMap<Ty, Vec<String>> {
    let mut targets: HashMap<Ty, Option<Vec<String>>> = HashMap::default();
    for body in bodies {
        for block in &body.blocks {
            for stmt in &block.stmts {
                let StmtKind::Assign(Place::Local(local), RValue::Closure { func, .. } | RValue::Member { func, .. }) =
                    &stmt.kind
                else {
                    continue;
                };
                let ty = body.ty_of(*local).inner();
                if !matches!(ty, Ty::Fn(_)) { continue; }
                let entry = targets.entry(ty.clone()).or_insert_with(|| Some(Vec::new()));
                if let Some(list) = entry
                    && !list.contains(func)
                {
                    if list.len() == MAX_TARGETS {
                        *entry = None;
                    } else {
                        list.push(func.clone());
                    }
                }
            }
        }
    }
    targets.into_iter().filter_map(|(ty, list)| list.filter(|l| !l.is_empty()).map(|l| (ty, l))).collect()
}

pub fn run(body: &mut Body, targets: &HashMap<Ty, Vec<String>>) -> usize {
    let n = body.locals.len();
    // `None` is "nothing assigned yet", `Some(None)` is "known to be unknown".
    let mut known: Vec<Option<Option<String>>> = vec![None; n];
    let mut copies: Vec<Vec<LocalId>> = vec![Vec::new(); n];

    let note = |known: &mut Vec<Option<Option<String>>>, l: LocalId, v: Option<String>| {
        let slot = &mut known[l as usize];
        match slot {
            None => *slot = Some(v),
            // Two assignments have to agree, or the local could be either.
            Some(cur) if *cur != v => *cur = None,
            Some(_) => {}
        }
    };

    for b in &body.blocks {
        for st in &b.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            match rv {
                RValue::Closure { func, .. } | RValue::Member { func, .. } => {
                    note(&mut known, *l, Some(func.clone()));
                }
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => copies[*l as usize].push(*m),
                    _ => note(&mut known, *l, None),
                },
                RValue::Load(Place::Local(m)) => copies[*l as usize].push(*m),
                _ => note(&mut known, *l, None),
            }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &b.term
        {
            note(&mut known, *l, None);
        }
    }
    for &p in &body.params {
        known[p as usize] = Some(None);
    }

    let mut changed = true;
    while changed {
        changed = false;
        for i in 0..n {
            if copies[i].is_empty() {
                continue;
            }
            let mut merged: Option<Option<String>> = known[i].clone();
            for &m in &copies[i] {
                let from = known[m as usize].clone().unwrap_or(Some(String::new()));
                merged = match merged {
                    None => Some(from),
                    Some(cur) if cur == from => Some(cur),
                    Some(_) => Some(None),
                };
            }
            if merged != known[i] {
                known[i] = merged;
                changed = true;
            }
        }
    }

    let lookup: HashMap<LocalId, String> = (0..n)
        .filter_map(|i| match &known[i] {
            Some(Some(f)) if !f.is_empty() => Some((i as LocalId, f.clone())),
            _ => None,
        })
        .collect();
    let mut hits = 0;
    let mut rewrite = |func: &mut Callee| {
        let Callee::Closure(o) = func else { return };
        let Some(l) = o.local() else { return };
        let Some(name) = lookup.get(&l) else { return };
        *func = Callee::Lambda { func: name.clone(), closure: o.clone() };
        hits += 1;
    };
    for b in &mut body.blocks {
        for st in &mut b.stmts {
            match &mut st.kind {
                StmtKind::Assign(_, RValue::Call { func, .. })
                | StmtKind::Eval(RValue::Call { func, .. }) => rewrite(func),
                _ => {}
            }
        }
        if let Term::Call { func, .. } = &mut b.term {
            rewrite(func);
        }
    }
    hits + guard_targets(body, targets)
}

fn guard_targets(body: &mut Body, targets: &HashMap<Ty, Vec<String>>) -> usize {
    let initial_blocks = body.blocks.len();
    let mut hits = 0;
    for block in 0..initial_blocks as BlockId {
        let target = match &body.blocks[block as usize].term {
            Term::Call { func, .. } => guarded_targets(body, func, targets),
            _ => None,
        };
        if let Some((closure, list)) = target {
            let original = std::mem::replace(&mut body.blocks[block as usize].term, Term::Unreachable);
            let Term::Call { func, args, dest, ret, unwind } = original else { unreachable!() };
            let (directs, fallback) = branch_on_code(body, block, closure.clone(), &list);
            for (direct, target) in directs.into_iter().zip(list) {
                body.blocks[direct as usize].term = Term::Call {
                    func: Callee::Lambda { func: target, closure: closure.clone() },
                    args: args.clone(),
                    dest: dest.clone(),
                    ret,
                    unwind,
                };
            }
            body.blocks[fallback as usize].term = Term::Call { func, args, dest, ret, unwind };
            hits += 1;
        }
        for index in (0..body.blocks[block as usize].stmts.len()).rev() {
            let target = match &body.blocks[block as usize].stmts[index].kind {
                StmtKind::Assign(_, RValue::Call { func, .. }) | StmtKind::Eval(RValue::Call { func, .. }) => {
                    guarded_targets(body, func, targets)
                }
                _ => None,
            };
            let Some((closure, list)) = target else { continue };
            let join = body.new_block();
            body.blocks[join as usize].stmts = body.blocks[block as usize].stmts.split_off(index + 1);
            body.blocks[join as usize].term = std::mem::replace(&mut body.blocks[block as usize].term, Term::Unreachable);
            let original = body.blocks[block as usize].stmts.pop().expect("call statement");
            let (directs, fallback) = branch_on_code(body, block, closure.clone(), &list);
            for (direct, target) in directs.into_iter().zip(list) {
                let mut specialized = original.clone();
                match &mut specialized.kind {
                    StmtKind::Assign(_, RValue::Call { func, .. }) | StmtKind::Eval(RValue::Call { func, .. }) => {
                        *func = Callee::Lambda { func: target, closure: closure.clone() };
                    }
                    _ => unreachable!(),
                }
                body.blocks[direct as usize].stmts.push(specialized);
                body.blocks[direct as usize].term = Term::Goto(join);
            }
            body.blocks[fallback as usize].stmts.push(original);
            body.blocks[fallback as usize].term = Term::Goto(join);
            hits += 1;
        }
    }
    hits
}

fn guarded_targets(body: &Body, callee: &Callee, targets: &HashMap<Ty, Vec<String>>) -> Option<(Operand, Vec<String>)> {
    let Callee::Closure(closure) = callee else { return None };
    let Some(Place::Local(local)) = closure.place() else { return None };
    let list = targets.get(body.ty_of(*local).inner())?;
    Some((closure.clone(), list.clone()))
}

/// The code pointer tested against each target in turn, a block for each
/// match, and the fallback the last test leaves, which is `unlikely`: a value
/// of the type that did not come from one of them.
fn branch_on_code(body: &mut Body, block: BlockId, closure: Operand, targets: &[String]) -> (Vec<BlockId>, BlockId) {
    let code = body.new_temp(Ty::Undef, Repr::F64);
    let base = closure.local().expect("a guarded closure is a local");
    body.blocks[block as usize].stmts.push(Stmt::new(StmtKind::Assign(Place::Local(code), RValue::Load(
        Place::Field { base, index: 0, owner: FieldOwner::Closure },
    )), Default::default()));
    let mut at = block;
    let mut directs = Vec::with_capacity(targets.len());
    for target in targets {
        let matches = body.new_temp(Ty::Bool, Repr::Int);
        body.blocks[at as usize].stmts.push(Stmt::new(StmtKind::Assign(Place::Local(matches), RValue::Binary(
            BinOp::Eq, Operand::Copy(Place::Local(code)), Operand::Const(Const::FnRef(target.to_string())),
        )), Default::default()));
        let direct = body.new_block();
        let next = body.new_block();
        body.blocks[at as usize].term = Term::If { cond: Operand::Copy(Place::Local(matches)), then: direct, else_: next };
        directs.push(direct);
        at = next;
    }
    body.blocks[at as usize].unlikely = true;
    (directs, at)
}
