use crate::mir::*;
use crate::ty::{Repr, Ty};
use rustc_hash::FxHashMap as HashMap;

mod wide;
pub mod storage;
mod number;
mod exact;
mod float;
mod returns;
mod arguments;

const SIGNED: u8 = 1;
const UNSIGNED: u8 = 2;
const UNBOUNDED: u8 = 4;
const NONNEGATIVE: u8 = 8;

fn normalise(kind: u8) -> u8 {
    if kind & !NONNEGATIVE == 0 { kind } else { kind & !NONNEGATIVE }
}

fn constructor(rv: &RValue) -> Option<(u8, &Operand)> {
    if let RValue::Call { func: Callee::Runtime(name), args } = rv
        && args.len() == 1
    {
        match *name {
            "ts_bigint_from_i64" => return Some((SIGNED, &args[0])),
            "ts_bigint_from_u64" => return Some((UNSIGNED, &args[0])),
            _ => {}
        }
    }
    None
}

fn source(rv: &RValue) -> Option<LocalId> {
    match rv {
        RValue::Use(Operand::Copy(Place::Local(l))) | RValue::Load(Place::Local(l)) => Some(*l),
        _ => None,
    }
}

fn call_kind(func: &Callee, returns: &HashMap<String, u8>) -> u8 {
    match func {
        Callee::Static(name) => returns.get(name.trim_start_matches('@')).copied().unwrap_or(UNBOUNDED),
        _ => UNBOUNDED,
    }
}

fn local_kinds(body: &Body, returns: &HashMap<String, u8>) -> Vec<u8> {
    let mut kinds: Vec<u8> = body.locals.iter().map(|l| {
        if l.ty == Ty::BigInt && !l.boxed && !l.cell && l.borrows.is_none() { 0 } else { UNBOUNDED }
    }).collect();
    for &param in &body.params { kinds[param as usize] = UNBOUNDED; }
    for l in uninitialised_reads(body) { kinds[l as usize] |= UNBOUNDED; }
    let mut copies = Vec::new();
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind {
                if let Some((kind, value)) = constructor(rv) {
                    kinds[*l as usize] |= if kind == SIGNED && matches!(value, Operand::Const(Const::Int(v)) if *v >= 0) {
                        NONNEGATIVE
                    } else { kind };
                }
                else if let Some(from) = source(rv) { copies.push((*l as usize, from as usize)); }
                else if let RValue::Call { func, .. } = rv { kinds[*l as usize] |= call_kind(func, returns); }
                else { kinds[*l as usize] |= UNBOUNDED; }
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&block.term) {
            kinds[l as usize] |= match &block.term {
                Term::Call { func, .. } => call_kind(func, returns),
                _ => UNBOUNDED,
            };
        }
    }
    loop {
        let mut changed = false;
        for &(to, from) in &copies {
            let merged = kinds[to] | kinds[from];
            changed |= merged != kinds[to];
            kinds[to] = merged;
        }
        if !changed { break; }
    }
    // An uninitialised copy cycle proves no representation.
    for kind in &mut kinds { if *kind == 0 { *kind = UNBOUNDED; } }
    loop {
        let mut changed = false;
        for &(to, from) in &copies {
            let merged = kinds[to] | kinds[from];
            changed |= merged != kinds[to];
            kinds[to] = merged;
        }
        if !changed { break; }
    }
    kinds.into_iter().map(normalise).collect()
}

pub fn run(bodies: &mut Vec<Body>, strings: &[String]) {
    let mut numbers = storage::returns(bodies);
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let max_threads = cores.clamp(1, 16);
    if bodies.len() >= 128 && max_threads > 1 {
        let chunk_len = bodies.len().div_ceil(max_threads);
        let numbers_ref = &numbers;
        std::thread::scope(|s| {
            for slice in bodies.chunks_mut(chunk_len) {
                s.spawn(move || {
                    for body in slice {
                        exact::run(body, numbers_ref);
                    }
                });
            }
        });
    } else {
        for body in bodies.iter_mut() { exact::run(body, &numbers); }
    }
    let mut returns: HashMap<String, u8> = bodies.iter().filter(|b| b.ret.0 == Ty::BigInt && !b.returns_bits)
        .map(|b| (b.name.clone(), UNBOUNDED)).collect();
    loop {
        let pruned = wide::prune_branches(bodies, &returns, &numbers, strings);
        let mut next = returns.clone();
        for body in bodies.iter().filter(|b| returns.contains_key(&b.name)) {
            let kinds = local_kinds(body, &returns);
            let mut result = 0;
            for block in &body.blocks {
                if let Term::Return(value) = &block.term {
                    result |= value.as_ref().and_then(Operand::local).map_or(UNBOUNDED, |l| kinds[l as usize]);
                }
            }
            next.insert(body.name.clone(), if result == 0 { UNBOUNDED } else { normalise(result) });
        }
        for (name, kind) in wide::return_kinds(bodies, &returns, &numbers, strings) {
            if next.contains_key(&name) { next.insert(name, kind); }
        }
        if next == returns && !pruned { break; }
        returns = next;
    }
    returns::run(bodies, &returns);
    wide::run(bodies, &returns, &numbers, strings);
    let callers = arguments::run(bodies, &mut returns, &mut numbers);
    for index in callers {
        wide::run(std::slice::from_mut(&mut bodies[index]), &returns, &numbers, strings);
    }
    if bodies.len() >= 128 && max_threads > 1 {
        let chunk_len = bodies.len().div_ceil(max_threads);
        let numbers_ref = &numbers;
        std::thread::scope(|s| {
            for slice in bodies.chunks_mut(chunk_len) {
                s.spawn(move || {
                    for body in slice {
                        number::run(body, numbers_ref);
                        float::run(body, numbers_ref);
                    }
                });
            }
        });
    } else {
        for body in bodies {
            number::run(body, &numbers);
            float::run(body, &numbers);
        }
    }
}
