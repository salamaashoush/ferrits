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

pub fn run(body: &mut Body) -> usize {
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
                RValue::Closure { func, .. } => note(&mut known, *l, Some(func.clone())),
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
    if lookup.is_empty() {
        return 0;
    }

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
    hits
}
