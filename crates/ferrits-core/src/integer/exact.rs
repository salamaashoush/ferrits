use super::*;
use rustc_hash::FxHashSet as HashSet;
use storage::{FULL, Width};

fn is_candidate(l: &LocalDecl) -> bool {
    l.ty.is_num() && l.repr == Repr::F64 && !l.boxed && !l.cell && l.borrows.is_none()
}

fn constant(value: &Operand) -> Option<i64> {
    match value {
        Operand::Const(Const::Int(n)) => Some(*n),
        Operand::Const(Const::F64(bits)) => {
            let n = f64::from_bits(*bits);
            (n.abs() < 9007199254740992.0 && n.trunc() == n).then_some(n as i64)
        }
        _ => None,
    }
}

fn constants(body: &Body, defs: &[Vec<RValue>], uninitialised: &HashSet<LocalId>) -> Vec<Option<i64>> {
    defs.iter().enumerate().map(|(l, defs)| {
        if body.params.contains(&(l as LocalId)) || uninitialised.contains(&(l as LocalId)) { return None; }
        let mut result = None;
        for rv in defs {
            let RValue::Use(value) = rv else { return None };
            let n = constant(value)?;
            if result.is_some_and(|old| old != n) { return None; }
            result = Some(n);
        }
        result
    }).collect()
}

fn operands<'a>(rv: &'a RValue, constants: &[Option<i64>]) -> Option<Vec<&'a Operand>> {
    match rv {
        RValue::Use(v) | RValue::Cast { op: CastOp::IntToF64, val: v } | RValue::Unary(UnOp::Neg, v) => Some(vec![v]),
        RValue::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul, a, b) => Some(vec![a, b]),
        RValue::Binary(BinOp::Rem, a, b) if constant(b).or_else(|| b.local().and_then(|l| constants[l as usize])).is_some_and(|n| n != 0) => Some(vec![a, b]),
        _ => None,
    }
}

fn bounds(
    body: &Body,
    defs: &[Vec<RValue>],
    constants: &[Option<i64>],
    returns: &storage::Returns,
    uninitialised: &HashSet<LocalId>,
) -> Vec<Option<Width>> {
    let mut widths = storage::bounds(body, returns);
    let candidate: Vec<bool> = body.locals.iter().map(is_candidate).collect();
    for (l, width) in widths.iter_mut().enumerate() { if candidate[l] { *width = None; } }
    for &l in &body.params { widths[l as usize] = Some(FULL); }
    for &l in uninitialised { widths[l as usize] = Some(FULL); }
    for finish_cycles in [false, true] {
        if finish_cycles { for width in &mut widths { if width.is_none() { *width = Some(FULL); } } }
        loop {
            let mut next = widths.clone();
            for (l, defs) in defs.iter().enumerate().filter(|(l, _)| candidate[*l]) {
                for rv in defs {
                    let width = match operands(rv, constants) {
                        Some(inputs) if inputs.iter().any(|v| storage::operand(v, &widths).is_some_and(|w| w.bits > 53)) => Some(FULL),
                        Some(inputs) if inputs.iter().any(|v| storage::operand(v, &widths).is_none()) => None,
                        Some(_) => storage::value(rv, &widths).map(|w| if w.bits <= 53 { w } else { FULL }),
                        None => Some(FULL),
                    };
                    if let Some(width) = width { next[l] = Some(next[l].map_or(width, |old| old.join(width))); }
                }
            }
            if next == widths { break; }
            widths = next;
        }
    }
    widths
}

fn conversion<'a>(func: &Callee, args: &'a [Operand], widths: &[Option<Width>]) -> Option<&'a Operand> {
    let Callee::Runtime("ts_bigint_from_f64" | "ts_f64_wrap_i64") = func else { return None };
    let [arg] = args else { return None };
    storage::operand(arg, widths).filter(|w| w.bits <= 53).map(|_| arg)
}

fn native(arg: &Operand, raw: &[Option<LocalId>]) -> Operand {
    if let Some(n) = constant(arg) { return Operand::Const(Const::Int(n)); }
    if let Some(l) = arg.local().and_then(|l| raw[l as usize]) { return Operand::Copy(Place::Local(l)); }
    arg.clone()
}

fn compute(rv: &RValue, raw: &[Option<LocalId>]) -> RValue {
    match rv {
        RValue::Use(v) | RValue::Cast { op: CastOp::IntToF64, val: v } => RValue::Use(native(v, raw)),
        RValue::Unary(op, v) => RValue::Unary(*op, native(v, raw)),
        RValue::Binary(op, a, b) => RValue::Binary(*op, native(a, raw), native(b, raw)),
        _ => unreachable!("unproven exact arithmetic"),
    }
}

pub(super) fn run(body: &mut Body, returns: &storage::Returns) {
    let mut has_conv = false;
    let mut needs_bounds = false;
    let mut needs_f64_bounds = false;
    let mut inspect = |func: &Callee, args: &[Operand]| {
        if matches!(func, Callee::Runtime("ts_bigint_from_f64" | "ts_f64_wrap_i64"))
            && let [arg] = args
        {
            has_conv = true;
            if let Some(l) = arg.local() {
                needs_bounds = true;
                if is_candidate(&body.locals[l as usize]) {
                    needs_f64_bounds = true;
                }
            }
        }
    };
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) = &stmt.kind {
                inspect(func, args);
            }
        }
        if let Term::Call { func, args, .. } = &block.term {
            inspect(func, args);
        }
    }
    if !has_conv {
        return;
    }
    let (defs, constants, widths) = if needs_f64_bounds {
        let defs = super::wide::definitions(body);
        let uninitialised = uninitialised_reads(body);
        let constants = constants(body, &defs, &uninitialised);
        let widths = bounds(body, &defs, &constants, returns, &uninitialised);
        (defs, constants, widths)
    } else if needs_bounds {
        (Vec::new(), Vec::new(), storage::bounds(body, returns))
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    let mut any_conv = false;
    let mut needed = vec![false; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) = &stmt.kind
                && let Some(arg) = conversion(func, args, &widths)
            {
                any_conv = true;
                if let Some(l) = arg.local() { needed[l as usize] = true; }
            }
        }
        if let Term::Call { func, args, .. } = &block.term
            && let Some(arg) = conversion(func, args, &widths)
        {
            any_conv = true;
            if let Some(l) = arg.local() { needed[l as usize] = true; }
        }
    }
    if !any_conv {
        return;
    }
    if needs_f64_bounds {
        loop {
            let mut changed = false;
            for (l, defs) in defs.iter().enumerate().filter(|(l, _)| body.locals[*l].repr == Repr::F64) {
                if !needed[l] { continue; }
                for rv in defs {
                    for input in operands(rv, &constants).expect("exact definition") {
                        if let Some(l) = input.local() { changed |= !needed[l as usize]; needed[l as usize] = true; }
                    }
                }
            }
            if !changed { break; }
        }
    }
    let raw: Vec<Option<LocalId>> = (0..needed.len()).map(|l| {
        (needed[l] && body.locals[l].repr == Repr::F64).then(|| body.new_local(Ty::Num, Repr::Int, None))
    }).collect();
    for block in &mut body.blocks {
        let mut out = Vec::new();
        for mut stmt in std::mem::take(&mut block.stmts) {
            if let StmtKind::Assign(Place::Local(l), rv) = &mut stmt.kind
                && let Some(dest) = raw.get(*l as usize).copied().flatten()
            { out.push(Stmt::new(StmtKind::Assign(Place::Local(dest), compute(rv, &raw)), stmt.span)); }
            if let StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) = &mut stmt.kind
                && let Some(arg) = conversion(func, args, &widths)
            {
                let value = native(arg, &raw);
                if matches!(func, Callee::Runtime("ts_bigint_from_f64")) {
                    *func = Callee::Runtime("ts_bigint_from_i64");
                    *args = vec![value];
                } else {
                    match &mut stmt.kind {
                        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => *rv = RValue::Use(value),
                        _ => unreachable!(),
                    }
                }
            }
            out.push(stmt);
        }
        block.stmts = out;
        if let Term::Call { func, args, dest, ret, .. } = &block.term
            && let Some(arg) = conversion(func, args, &widths)
        {
            let value = native(arg, &raw);
            if matches!(func, Callee::Runtime("ts_bigint_from_f64")) {
                if let Term::Call { func, args, .. } = &mut block.term {
                    *func = Callee::Runtime("ts_bigint_from_i64"); *args = vec![value];
                }
            } else {
                if let Some(dest) = dest { block.stmts.push(Stmt::new(StmtKind::Assign(dest.clone(), RValue::Use(value)), block.span)); }
                block.term = Term::Goto(*ret);
            }
        }
    }
}
