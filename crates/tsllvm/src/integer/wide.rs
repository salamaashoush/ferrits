use super::*;
use num_traits::ToPrimitive;

mod range;

const UNKNOWN: u16 = 129;
#[derive(Clone, Copy)]
struct Words {
    low: LocalId,
    high: Option<LocalId>,
    unsigned: bool,
}

#[derive(Clone)]
enum Op {
    Construct(u8, Operand),
    Literal(i128),
    Copy(LocalId),
    Binary(BinOp, LocalId, LocalId),
    Shift(LocalId, i64),
    DynamicShift(LocalId, LocalId, bool),
}

pub(super) fn definitions(body: &Body) -> Vec<Vec<RValue>> {
    let mut out = vec![Vec::new(); body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind {
                out[*l as usize].push(rv.clone());
            }
        }
        if let Term::Call { func, args, dest: Some(Place::Local(l)), .. } = &block.term {
            out[*l as usize].push(RValue::Call { func: func.clone(), args: args.clone() });
        } else if let Some(l) = crate::mir::terminator_writes(&block.term) {
            out[l as usize].push(RValue::Use(Operand::Const(Const::Undef)));
        }
    }
    out
}

fn literal(rv: &RValue, literals: &HashMap<u32, i128>) -> Option<i128> {
    let RValue::Call { func: Callee::Runtime("ts_bigint_literal"), args } = rv else { return None };
    let [Operand::Const(Const::BigIntSlot(_)), Operand::Const(Const::Str(index))] = args.as_slice() else { return None };
    literals.get(index).copied()
}

fn constants(defs: &[Vec<RValue>], body: &Body, literals: &HashMap<u32, i128>) -> Vec<Option<i64>> {
    let mut values = vec![None; defs.len()];
    let uninitialised = uninitialised_reads(body);
    loop {
        let mut next = values.clone();
        for (l, defs) in defs.iter().enumerate() {
            if body.params.contains(&(l as LocalId)) || uninitialised.contains(&(l as LocalId)) { continue; }
            let mut result = None;
            for rv in defs {
                let value = match constructor(rv) {
                    Some((SIGNED, Operand::Const(Const::Int(value)))) => Some(*value),
                    _ => literal(rv, literals).and_then(|n| i64::try_from(n).ok()).or_else(|| source(rv).and_then(|l| values[l as usize])),
                };
                if value.is_none() || result.is_some_and(|v| Some(v) != value) { result = None; break; }
                result = value;
            }
            next[l] = result;
        }
        if next == values { return values; }
        values = next;
    }
}

fn cached_locals(body: &Body, defs: &[Vec<RValue>], literals: &HashMap<u32, i128>) -> Vec<bool> {
    let mut cached: Vec<bool> = body.locals.iter().map(|l| l.ty == Ty::BigInt && !l.boxed && !l.cell && l.borrows.is_none()).collect();
    for &l in &body.params { cached[l as usize] = false; }
    for l in uninitialised_reads(body) { cached[l as usize] = false; }
    loop {
        let mut next = cached.clone();
        for (l, defs) in defs.iter().enumerate() {
            for rv in defs {
                next[l] &= literal(rv, literals).is_some()
                    || matches!(constructor(rv), Some((_, Operand::Const(Const::Int(_)))))
                    || source(rv).is_some_and(|l| cached[l as usize]);
            }
        }
        if next == cached { return cached; }
        cached = next;
    }
}

fn operation(rv: &RValue, constants: &[Option<i64>], literals: &HashMap<u32, i128>) -> Option<Op> {
    if let Some((kind, value)) = constructor(rv) { return Some(Op::Construct(kind, value.clone())); }
    if let Some(value) = literal(rv, literals) { return Some(Op::Literal(value)); }
    if let Some(l) = source(rv) { return Some(Op::Copy(l)); }
    let RValue::Call { func: Callee::Runtime(name), args } = rv else { return None };
    let [Operand::Copy(Place::Local(a)), Operand::Copy(Place::Local(b))] = args.as_slice() else { return None };
    let op = match *name {
        "ts_bigint_add" => BinOp::Add, "ts_bigint_sub" => BinOp::Sub,
        "ts_bigint_mul" => BinOp::Mul, "ts_bigint_div" => BinOp::Div, "ts_bigint_rem" => BinOp::Rem,
        "ts_bigint_and" => BinOp::BitAnd, "ts_bigint_or" => BinOp::BitOr, "ts_bigint_xor" => BinOp::BitXor,
        "ts_bigint_shl" | "ts_bigint_shr" => {
            if let Some(count) = constants[*b as usize]
                && let Some(right) = if *name == "ts_bigint_shr" { Some(count) } else { count.checked_neg() }
                && right.unsigned_abs() < 128
            { return Some(Op::Shift(*a, right)); }
            return Some(Op::DynamicShift(*a, *b, *name == "ts_bigint_shr"));
        }
        _ => return None,
    };
    Some(Op::Binary(op, *a, *b))
}

fn inputs(op: &Op) -> Vec<LocalId> {
    match op {
        Op::Construct(..) | Op::Literal(_) => Vec::new(),
        Op::Copy(a) | Op::Shift(a, _) => vec![*a],
        Op::Binary(_, a, b) | Op::DynamicShift(a, b, _) => vec![*a, *b],
    }
}

fn nonnegative(body: &Body, defs: &[Vec<RValue>], constants: &[Option<i64>], returns: &HashMap<String, u8>, literals: &HashMap<u32, i128>) -> Vec<bool> {
    let mut facts: Vec<bool> = body.locals.iter().map(|l| l.ty == Ty::BigInt && !l.boxed && !l.cell && l.borrows.is_none()).collect();
    for &l in &body.params { facts[l as usize] = false; }
    for l in uninitialised_reads(body) { facts[l as usize] = false; }
    loop {
        let mut next = facts.clone();
        for (l, defs) in defs.iter().enumerate() {
            for rv in defs {
                let positive = match operation(rv, constants, literals) {
                    Some(Op::Construct(UNSIGNED | NONNEGATIVE, _)) => true,
                    Some(Op::Literal(n)) => n >= 0,
                    Some(Op::Construct(_, Operand::Const(Const::Int(n)))) => n >= 0,
                    Some(Op::Copy(a) | Op::Shift(a, _) | Op::DynamicShift(a, _, _)) => facts[a as usize],
                    Some(Op::Binary(BinOp::BitAnd, a, b)) => facts[a as usize] || facts[b as usize],
                    Some(Op::Binary(BinOp::Add | BinOp::Mul | BinOp::Div | BinOp::BitOr | BinOp::BitXor, a, b)) => facts[a as usize] && facts[b as usize],
                    Some(Op::Binary(BinOp::Rem, a, _)) => facts[a as usize],
                    _ => if let RValue::Call { func, .. } = rv { matches!(call_kind(func, returns), UNSIGNED | NONNEGATIVE) } else { false },
                };
                next[l] &= positive;
            }
        }
        if next == facts { return facts; }
        facts = next;
    }
}

fn bound(op: &Op, bounds: &[u16], nonnegative: &[bool]) -> u16 {
    if let Op::Binary(BinOp::BitAnd, a, b) = op {
        let limits: Vec<_> = [*a, *b].into_iter().filter(|l| nonnegative[*l as usize]).map(|l| bounds[l as usize]).collect();
        if let Some(bits) = limits.iter().copied().filter(|bits| *bits != 0 && *bits != UNKNOWN).min() { return bits; }
        if limits.contains(&0) { return 0; }
        if !limits.is_empty() { return UNKNOWN; }
    }
    let inputs = inputs(op);
    if inputs.iter().any(|l| bounds[*l as usize] == UNKNOWN) { return UNKNOWN; }
    if inputs.iter().any(|l| bounds[*l as usize] == 0) { return 0; }
    let result = match op {
        Op::Construct(UNSIGNED, _) => 65,
        Op::Literal(n) => {
            let magnitude = if *n < 0 { !(*n as u128) } else { *n as u128 };
            (129 - magnitude.leading_zeros()) as u16
        }
        Op::Construct(_, Operand::Const(Const::Int(v))) => {
            let magnitude = if *v < 0 { !(*v as u64) } else { *v as u64 };
            (65 - magnitude.leading_zeros()) as u16
        }
        Op::Construct(..) => 64,
        Op::Copy(a) => bounds[*a as usize],
        Op::Shift(a, right) => {
            if *right < 0 { bounds[*a as usize] + (-right) as u16 }
            else { bounds[*a as usize].saturating_sub(*right as u16).max(1) }
        }
        Op::DynamicShift(a, b, right) => {
            let a = bounds[*a as usize];
            if *right && nonnegative[*b as usize] { a }
            else {
                let count_bits = bounds[*b as usize];
                if count_bits > 8 { UNKNOWN }
                else {
                    let magnitude = (1u16 << (count_bits - 1)) - u16::from(!*right);
                    a.saturating_add(magnitude)
                }
            }
        }
        Op::Binary(op, a, b) => {
            let nonnegative_operand = nonnegative[*a as usize] || nonnegative[*b as usize];
            let (a, b) = (bounds[*a as usize], bounds[*b as usize]);
            match op {
                BinOp::Add | BinOp::Sub => a.max(b) + 1,
                BinOp::Mul => a + b - u16::from(nonnegative_operand),
                BinOp::Div => a + u16::from(!nonnegative_operand),
                BinOp::Rem => if a == 128 && !nonnegative_operand { UNKNOWN } else { a.min(b) },
                _ => a.max(b),
            }
        }
    };
    result.min(UNKNOWN)
}

fn bounds(body: &Body, defs: &[Vec<RValue>], constants: &[Option<i64>], nonnegative: &[bool], returns: &HashMap<String, u8>, literals: &HashMap<u32, i128>, ranges: &[Option<range::Range>]) -> Vec<u16> {
    let mut bounds: Vec<u16> = body.locals.iter().map(|l| {
        if l.ty == Ty::BigInt && !l.boxed && !l.cell && l.borrows.is_none() { 0 } else { UNKNOWN }
    }).collect();
    for &l in &body.params { bounds[l as usize] = UNKNOWN; }
    for l in uninitialised_reads(body) { bounds[l as usize] = UNKNOWN; }
    for finish_cycles in [false, true] {
        if finish_cycles { for b in &mut bounds { if *b == 0 { *b = UNKNOWN; } } }
        loop {
            let mut next = bounds.clone();
            for (l, defs) in defs.iter().enumerate() {
                for rv in defs {
                    let bits = if let Some(op) = operation(rv, constants, literals) { bound(&op, &bounds, nonnegative) }
                        else if let RValue::Call { func, .. } = rv {
                            match call_kind(func, returns) { SIGNED | NONNEGATIVE => 64, UNSIGNED => 65, _ => UNKNOWN }
                        } else { UNKNOWN };
                    next[l] = next[l].max(bits);
                }
                if let Some(range) = ranges[l] { next[l] = next[l].min(range.bits()); }
            }
            if next == bounds { break; }
            bounds = next;
        }
    }
    bounds
}

fn local(l: LocalId) -> Operand { Operand::Copy(Place::Local(l)) }

fn recurrence(defs: &[Vec<RValue>], local: LocalId) -> bool {
    let mut seen = vec![false; defs.len()];
    let mut work = vec![local];
    while let Some(at) = work.pop() {
        if seen[at as usize] { continue; }
        seen[at as usize] = true;
        for rv in &defs[at as usize] {
            for from in crate::mir::statement_effects(&StmtKind::Eval(rv.clone())).0 {
                if from == local { return true; }
                work.push(from);
            }
        }
    }
    false
}

fn int(v: i64) -> Operand { Operand::Const(Const::Int(v)) }
fn assign(l: LocalId, rv: RValue, span: oxc_span::Span) -> Stmt {
    Stmt::new(StmtKind::Assign(Place::Local(l), rv), span)
}

fn materialise(reads: Vec<LocalId>, raw: &[Option<Words>], bits: &[u16], kinds: &[u8], cached: &[bool], span: oxc_span::Span, out: &mut Vec<Stmt>) {
    let mut reads = reads;
    reads.sort_unstable();
    reads.dedup();
    for l in reads {
        if let Some(words) = raw.get(l as usize).copied().flatten() {
            if cached[l as usize] { continue; }
            let (name, args) = if bits[l as usize] <= 64 { ("ts_bigint_from_i64", vec![local(words.low)]) }
                else if kinds[l as usize] == UNSIGNED { ("ts_bigint_from_u64", vec![local(words.low)]) }
                else { ("ts_bigint_from_i128_words", vec![local(words.low), local(words.high.expect("wide storage"))]) };
            out.push(assign(l, RValue::Call { func: Callee::Runtime(name), args }, span));
        }
    }
}

fn capture(l: LocalId, words: Words, kind: u8, span: oxc_span::Span) -> Vec<Stmt> {
    let mut out = vec![assign(words.low, RValue::Call { func: Callee::Runtime("ts_bigint_word"), args: vec![local(l), int(0)] }, span)];
    let Some(dest) = words.high else { return out };
    let high = match kind {
        SIGNED => RValue::Binary(BinOp::Shr, local(words.low), int(63)),
        UNSIGNED | NONNEGATIVE => RValue::Use(int(0)),
        _ => RValue::Call { func: Callee::Runtime("ts_bigint_word"), args: vec![local(l), int(1)] },
    };
    out.push(assign(dest, high, span));
    out
}

fn expression(body: &mut Body, words: Words, args: &mut Vec<Operand>, out: &mut Vec<Stmt>, span: oxc_span::Span) -> Box<IntegerExpr> {
    let hi = if let Some(hi) = words.high { local(hi) }
        else if words.unsigned { int(0) }
        else {
            let hi = body.new_local(Ty::Num, Repr::Int, None);
            out.push(assign(hi, RValue::Binary(BinOp::Shr, local(words.low), int(63)), span));
            local(hi)
        };
    let index = args.len();
    args.extend([local(words.low), hi]);
    Box::new(IntegerExpr { width: 128, op: IntegerOp::Words { low: index, high: Some(index + 1) } })
}

fn comparison(body: &mut Body, rv: &RValue, raw: &[Option<Words>], out: &mut Vec<Stmt>, span: oxc_span::Span) -> Option<RValue> {
    let RValue::Call { func: Callee::Runtime("ts_bigint_cmp"), args } = rv else { return None };
    let [a, b] = args.as_slice() else { return None };
    let a = raw[a.local()? as usize]?;
    let b = raw[b.local()? as usize]?;
    let mut args = Vec::new();
    let a = expression(body, a, &mut args, out, span);
    let b = expression(body, b, &mut args, out, span);
    let less = Box::new(IntegerExpr { width: 128, op: IntegerOp::Binary(BinOp::Lt, a.clone(), b.clone()) });
    let greater = Box::new(IntegerExpr { width: 128, op: IntegerOp::Binary(BinOp::Gt, a, b) });
    let less_local = body.new_local(Ty::Num, Repr::Int, None);
    let greater_local = body.new_local(Ty::Num, Repr::Int, None);
    for (dest, value) in [(less_local, less), (greater_local, greater)] {
        out.push(assign(dest, RValue::Integer {
            expr: Box::new(IntegerExpr { width: 64, op: IntegerOp::Truncate(value) }),
            args: args.clone(), signed: false,
        }, span));
    }
    Some(RValue::Binary(BinOp::Sub, local(greater_local), local(less_local)))
}

fn compute(body: &mut Body, l: LocalId, op: &Op, raw: &[Option<Words>], span: oxc_span::Span) -> Vec<Stmt> {
    let dest = raw[l as usize].expect("promoted destination");
    if let Op::Literal(value) = op {
        let mut out = vec![assign(dest.low, RValue::Use(int(*value as i64)), span)];
        if let Some(hi) = dest.high { out.push(assign(hi, RValue::Use(int((value >> 64) as i64)), span)); }
        return out;
    }
    if let Op::Construct(kind, arg) = op {
        let lo = body.new_local(Ty::Num, Repr::Int, None);
        let mut out = vec![assign(lo, RValue::Use(arg.clone()), span)];
        if let Some(hi) = dest.high {
            let value = if *kind == SIGNED { RValue::Binary(BinOp::Shr, local(lo), int(63)) } else { RValue::Use(int(0)) };
            out.push(assign(hi, value, span));
        }
        out.push(assign(dest.low, RValue::Use(local(lo)), span));
        return out;
    }
    let mut args = Vec::new();
    let mut out = Vec::new();
    let mut words = |l: LocalId| expression(body, raw[l as usize].expect("bounded operand"), &mut args, &mut out, span);
    let expr = match op {
        Op::Construct(..) | Op::Literal(_) => unreachable!(),
        Op::Copy(a) => words(*a),
        Op::Binary(op @ (BinOp::Div | BinOp::Rem), a, b)
            if raw[*a as usize].unwrap().unsigned && raw[*b as usize].unwrap().unsigned => {
                Box::new(IntegerExpr { width: 128, op: IntegerOp::UnsignedDivision {
                    remainder: *op == BinOp::Rem, dividend: words(*a), divisor: words(*b),
                } })
            }
        Op::Binary(op, a, b) => Box::new(IntegerExpr { width: 128, op: IntegerOp::Binary(*op, words(*a), words(*b)) }),
        Op::Shift(a, right) => Box::new(IntegerExpr { width: 128, op: if *right >= 0 {
            IntegerOp::ArithmeticShift { right: *right as u32, value: words(*a) }
        } else { IntegerOp::Shift { right: *right, value: words(*a) } } }),
        Op::DynamicShift(a, b, right) => Box::new(IntegerExpr { width: 128,
            op: IntegerOp::DynamicShift { right: *right, value: words(*a), count: words(*b) } }),
    };
    store_expression(body, dest, expr, args, out, span)
}

fn store_expression(body: &mut Body, dest: Words, expr: Box<IntegerExpr>, args: Vec<Operand>, mut out: Vec<Stmt>, span: oxc_span::Span) -> Vec<Stmt> {
    let lo = body.new_local(Ty::Num, Repr::Int, None);
    out.push(assign(lo, RValue::Integer { expr: Box::new(IntegerExpr { width: 64, op: IntegerOp::Truncate(expr.clone()) }), args: args.clone(), signed: false }, span));
    if let Some(hi) = dest.high {
        let value = body.new_local(Ty::Num, Repr::Int, None);
        out.push(assign(value, RValue::Integer { expr: Box::new(IntegerExpr { width: 64, op: IntegerOp::Shift { right: 64, value: expr } }), args, signed: false }, span));
        out.push(assign(hi, RValue::Use(local(value)), span));
    }
    out.push(assign(dest.low, RValue::Use(local(lo)), span));
    out
}

struct DivisionFacts<'a> {
    raw: &'a [Option<Words>],
    bits: &'a [u16],
    constants: &'a [Option<i64>],
    scalar: bool,
    operands: Option<(range::Range, range::Range)>,
}

fn division(body: &mut Body, l: LocalId, op: &Op, facts: DivisionFacts<'_>, span: oxc_span::Span, ret: BlockId) -> BlockId {
    let DivisionFacts { raw, bits, constants, scalar, operands } = facts;
    let wide = body.new_block();
    body.blocks[wide as usize].stmts = compute(body, l, op, raw, span);
    body.blocks[wide as usize].term = Term::Goto(ret);
    let Op::Binary(operator @ (BinOp::Div | BinOp::Rem), a, b) = op else { return wide };
    let unsigned = operands.is_some_and(|(a, b)| a.lo >= 0 && b.lo >= 0)
        || (raw[*a as usize].unwrap().unsigned && raw[*b as usize].unwrap().unsigned);
    let limit = if unsigned { 65 } else { 64 };
    if scalar && bits[*a as usize] > limit && bits[*b as usize] <= limit && constants[*b as usize].is_none() {
        let mut args = Vec::new();
        let mut out = Vec::new();
        let dividend = expression(body, raw[*a as usize].unwrap(), &mut args, &mut out, span);
        let low = args.len();
        args.push(local(raw[*b as usize].unwrap().low));
        let divisor = Box::new(IntegerExpr { width: 64, op: IntegerOp::Words { low, high: None } });
        let expr = Box::new(IntegerExpr { width: 128, op: IntegerOp::WordDivision {
            signed: !unsigned, remainder: *operator == BinOp::Rem, dividend, divisor,
        } });
        body.blocks[wide as usize].stmts = store_expression(body, raw[l as usize].unwrap(), expr, args, out, span);
        return wide;
    }
    if bits[*a as usize] > limit || bits[*b as usize] > limit { return wide; }
    let a = raw[*a as usize].expect("bounded dividend");
    let b = raw[*b as usize].expect("bounded divisor");
    let dest = raw[l as usize].expect("bounded result");
    let narrow = body.new_block();
    let value = body.new_local(Ty::Num, Repr::Int, None);
    let operation = if unsigned {
        let word = |low| Box::new(IntegerExpr { width: 64, op: IntegerOp::Words { low, high: None } });
        RValue::Integer { expr: Box::new(IntegerExpr { width: 64, op: IntegerOp::UnsignedDivision {
            remainder: *operator == BinOp::Rem, dividend: word(0), divisor: word(1),
        } }), args: vec![local(a.low), local(b.low)], signed: false }
    } else { RValue::Binary(*operator, local(a.low), local(b.low)) };
    let mut stmts = vec![assign(value, operation, span)];
    if let Some(high) = dest.high {
        let extension = if unsigned { RValue::Use(int(0)) }
            else { RValue::Binary(BinOp::Shr, local(value), int(63)) };
        stmts.push(assign(high, extension, span));
    }
    stmts.push(assign(dest.low, RValue::Use(local(value)), span));
    body.blocks[narrow as usize].stmts = stmts;
    body.blocks[narrow as usize].term = Term::Goto(ret);
    if unsigned { return narrow; }
    let entry = body.new_block();
    let negation = body.new_local(Ty::Bool, Repr::Int, None);
    body.blocks[entry as usize].stmts = vec![assign(negation, RValue::Binary(BinOp::Eq, local(b.low), int(-1)), span)];
    body.blocks[entry as usize].term = Term::If { cond: local(negation), then: wide, else_: narrow };
    entry
}

fn promote(body: &mut Body, returns: &HashMap<String, u8>, numbers: &storage::Returns, literals: &HashMap<u32, i128>) {
    if !body.locals.iter().any(|local| local.ty == Ty::BigInt) { return; }
    let mut needed = vec![false; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(_, RValue::Call { func: Callee::Runtime(name @ ("ts_bigint_word" | "ts_bigint_cmp" | "ts_bigint_to_f64")), args }) = &stmt.kind {
                for arg in args.iter().take(if *name == "ts_bigint_cmp" { 2 } else { 1 }) {
                    if let Some(l) = arg.local() { needed[l as usize] = true; }
                }
            }
        }
    }
    let cycles = crate::mir::blocks_on_a_cycle(body);
    let defs = definitions(body);
    let constants = constants(&defs, body, literals);
    let cached = cached_locals(body, &defs, literals);
    let ranges = range::bounds(body, returns, numbers, literals);
    let mut nonnegative = nonnegative(body, &defs, &constants, returns, literals);
    for (positive, range) in nonnegative.iter_mut().zip(&ranges.locals) {
        *positive |= range.is_some_and(|r| r.lo >= 0);
    }
    let bits = bounds(body, &defs, &constants, &nonnegative, returns, literals, &ranges.locals);
    let kinds = local_kinds(body, returns);
    // A boxed return or store still benefits from native arithmetic; only the
    // boundary needs materialization, not every intermediate operation.
    for (local, definitions) in defs.iter().enumerate() {
        needed[local] |= bits[local] < UNKNOWN && definitions.iter().any(|rv|
            matches!(operation(rv, &constants, literals), Some(Op::Binary(..) | Op::Shift(..) | Op::DynamicShift(..))));
    }
    if !needed.iter().any(|needed| *needed) { return; }
    loop {
        let mut changed = false;
        for (l, defs) in defs.iter().enumerate() {
            if !needed[l] || bits[l] == UNKNOWN { continue; }
            for rv in defs {
                if let Some(op) = operation(rv, &constants, literals) {
                    for input in inputs(&op) {
                        changed |= !needed[input as usize];
                        needed[input as usize] = true;
                    }
                }
            }
        }
        if !changed { break; }
    }
    let raw: Vec<Option<Words>> = (0..bits.len()).map(|l| {
        // Keep persistent values at merges instead of allocating replacements.
        let preserves_cache = cached[l] || !defs[l].iter().any(|rv| literal(rv, literals).is_some())
            || recurrence(&defs, l as LocalId);
        (needed[l] && bits[l] < UNKNOWN && preserves_cache).then(|| Words {
            low: body.new_local(Ty::Num, Repr::Int, None),
            high: (bits[l] > 64 && kinds[l] != UNSIGNED).then(|| body.new_local(Ty::Num, Repr::Int, None)),
            unsigned: nonnegative[l],
        })
    }).collect();
    if raw.iter().all(Option::is_none) { return; }
    let count = body.blocks.len();
    for index in 0..count {
        let mut out = Vec::new();
        for mut stmt in std::mem::take(&mut body.blocks[index].stmts) {
            let mut after = Vec::new();
            if let StmtKind::Assign(Place::Local(l), rv) = &mut stmt.kind {
                if let Some(value) = comparison(body, rv, &raw, &mut out, stmt.span) { *rv = value; }
                if let Some(words) = raw[*l as usize] {
                    if let Some(op) = operation(rv, &constants, literals)
                        && !matches!(op, Op::Binary(BinOp::Div | BinOp::Rem, ..))
                        && inputs(&op).iter().all(|l| raw[*l as usize].is_some())
                    {
                        out.extend(compute(body, *l, &op, &raw, stmt.span));
                        if cached[*l as usize] { out.push(stmt); }
                        continue;
                    }
                    let kind = if let RValue::Call { func, .. } = rv { call_kind(func, returns) } else { UNBOUNDED };
                    after = capture(*l, words, kind, stmt.span);
                } else if let RValue::Call { func: Callee::Runtime("ts_bigint_to_f64"), args } = rv
                    && let [Operand::Copy(Place::Local(from))] = args.as_slice()
                    && bits[*from as usize] <= 64
                    && let Some(words) = raw[*from as usize]
                {
                    let width = bits[*from as usize];
                    let value = if width < 64 {
                        let narrow = body.new_local(Ty::Num, Repr::Int, None);
                        out.push(assign(narrow, RValue::Integer {
                            expr: Box::new(IntegerExpr { width: u32::from(width), op: IntegerOp::Words { low: 0, high: None } }),
                            args: vec![local(words.low)], signed: true,
                        }, stmt.span));
                        local(narrow)
                    } else { local(words.low) };
                    *rv = RValue::Cast { op: CastOp::IntToF64, val: value };
                } else if let RValue::Call { func: Callee::Runtime("ts_bigint_word"), args } = rv
                    && let [Operand::Copy(Place::Local(from)), Operand::Const(Const::Int(word))] = args.as_slice()
                    && let Some(words) = raw[*from as usize]
                    && *word >= 0
                {
                    *rv = if *word == 0 { RValue::Use(local(words.low)) }
                        else if let Some(hi) = words.high {
                            if *word == 1 { RValue::Use(local(hi)) } else { RValue::Binary(BinOp::Shr, local(hi), int(63)) }
                        } else if words.unsigned { RValue::Use(int(0)) }
                        else { RValue::Binary(BinOp::Shr, local(words.low), int(63)) };
                }
            }
            materialise(crate::mir::statement_effects(&stmt.kind).0, &raw, &bits, &kinds, &cached, stmt.span, &mut out);
            out.push(stmt);
            out.extend(after);
        }
        let span = body.blocks[index].span;
        let term = body.blocks[index].term.clone();
        if let Term::Call { func, args, dest: Some(Place::Local(l)), ret, .. } = &term
            && let Some(words) = raw[*l as usize]
        {
            if let Some(op) = operation(&RValue::Call { func: func.clone(), args: args.clone() }, &constants, literals)
                && inputs(&op).iter().all(|l| raw[*l as usize].is_some())
            {
                // Inline assembly blocks LLVM loop vectorization. Preserve its
                // wide operation when independent iterations may use SIMD.
                let scalar = !cycles.contains(&(index as BlockId)) || recurrence(&defs, *l);
                let facts = DivisionFacts { raw: &raw, bits: &bits, constants: &constants, scalar, operands: ranges.divisions[index] };
                let next = division(body, *l, &op, facts, span, *ret);
                if let Op::Binary(BinOp::Div | BinOp::Rem, _, divisor) = op {
                    let words = raw[divisor as usize].expect("bounded divisor");
                    let joined = body.new_local(Ty::Num, Repr::Int, None);
                    let zero = body.new_local(Ty::Bool, Repr::Int, None);
                    let value = if let Some(hi) = words.high { RValue::Binary(BinOp::BitOr, local(words.low), local(hi)) }
                        else { RValue::Use(local(words.low)) };
                    out.push(assign(joined, value, span));
                    out.push(assign(zero, RValue::Binary(BinOp::Eq, local(joined), int(0)), span));
                    let fail = body.new_block();
                    let unreachable = body.new_block();
                    let mut error = term.clone();
                    if let Term::Call { dest, ret, .. } = &mut error { *dest = None; *ret = unreachable; }
                    let mut stmts = Vec::new();
                    materialise(crate::mir::terminator_reads(&error), &raw, &bits, &kinds, &cached, span, &mut stmts);
                    body.blocks[fail as usize].stmts = stmts;
                    body.blocks[fail as usize].term = error;
                    body.blocks[unreachable as usize].term = Term::Unreachable;
                    body.blocks[index].term = Term::If { cond: local(zero), then: fail, else_: next };
                } else { body.blocks[index].term = Term::Goto(next); }
                body.blocks[index].stmts = out;
                continue;
            }
            let bridge = body.new_block();
            body.blocks[bridge as usize].stmts = capture(*l, words, call_kind(func, returns), span);
            body.blocks[bridge as usize].term = Term::Goto(*ret);
            if let Term::Call { ret, .. } = &mut body.blocks[index].term { *ret = bridge; }
        }
        materialise(crate::mir::terminator_reads(&body.blocks[index].term), &raw, &bits, &kinds, &cached, span, &mut out);
        body.blocks[index].stmts = out;
    }
}

fn literal_values(strings: &[String]) -> HashMap<u32, i128> {
    strings.iter().enumerate().filter_map(|(i, text)| {
        crate::fold::parse_bigint(text)?.to_i128().map(|n| (i as u32, n))
    }).collect()
}

pub(super) fn run(bodies: &mut [Body], returns: &HashMap<String, u8>, numbers: &storage::Returns, strings: &[String]) {
    let literals = literal_values(strings);
    for body in bodies { promote(body, returns, numbers, &literals); }
}

pub(super) fn prune_branches(bodies: &mut [Body], returns: &HashMap<String, u8>, numbers: &storage::Returns, strings: &[String]) -> bool {
    let literals = literal_values(strings);
    let mut changed = false;
    for body in bodies.iter_mut().filter(|body| body.locals.iter().any(|local| local.ty == Ty::BigInt)) {
        let ranges = range::bounds(body, returns, numbers, &literals);
        let mut pruned = false;
        for (block, successor) in body.blocks.iter_mut().zip(ranges.branches) {
            if let Some(successor) = successor {
                // Keep all condition producers: a proven result does not make a
                // preceding arithmetic operation or call safe to discard.
                block.term = Term::Goto(successor);
                pruned = true;
            }
        }
        if pruned { crate::mir::clear_unreachable(body); }
        changed |= pruned;
    }
    changed
}

pub(super) fn return_kinds(bodies: &[Body], returns: &HashMap<String, u8>, numbers: &storage::Returns, strings: &[String]) -> HashMap<String, u8> {
    let literals = literal_values(strings);
    bodies.iter().filter(|body| body.ret.0 == Ty::BigInt && !body.returns_bits).filter_map(|body| {
        let ranges = range::bounds(body, returns, numbers, &literals);
        let mut returned: Option<range::Range> = None;
        for block in &body.blocks {
            if let Term::Return(value) = &block.term {
                let local = value.as_ref()?.local()?;
                let value = ranges.locals[local as usize]?;
                returned = Some(returned.map_or(value, |old| range::Range {
                    lo: old.lo.min(value.lo), hi: old.hi.max(value.hi),
                }));
            }
        }
        let value = returned?;
        let kind = if value.lo >= 0 && value.hi <= i128::from(i64::MAX) { NONNEGATIVE }
            else if value.lo >= i128::from(i64::MIN) && value.hi <= i128::from(i64::MAX) { SIGNED }
            else if value.lo >= 0 && value.hi <= i128::from(u64::MAX) { UNSIGNED }
            else { return None; };
        Some((body.name.clone(), kind))
    }).collect()
}
