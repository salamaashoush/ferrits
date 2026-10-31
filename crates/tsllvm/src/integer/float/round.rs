use super::*;

const FINEST: i16 = -1074;
const ZERO: i16 = 1024;

fn constant(value: f64) -> i16 {
    if !value.is_finite() { return FINEST; }
    if value == 0.0 { return ZERO; }
    let bits = value.to_bits() & i64::MAX as u64;
    let exponent = (bits >> 52) as i16;
    let fraction = bits & ((1u64 << 52) - 1);
    if exponent == 0 { FINEST + fraction.trailing_zeros() as i16 }
    else { exponent - 1023 - 52 + (fraction | (1u64 << 52)).trailing_zeros() as i16 }
}

fn quantum(value: &Operand, quanta: &[i16]) -> i16 {
    match value {
        Operand::Const(Const::Int(n)) => if *n == 0 { ZERO } else { n.unsigned_abs().trailing_zeros() as i16 },
        Operand::Const(Const::F64(bits)) => constant(f64::from_bits(*bits)),
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => quanta[*l as usize],
        _ => FINEST,
    }
}

fn power(value: &Operand, ranges: &[Option<Interval>]) -> Option<i16> {
    let range = operand(value, ranges)?;
    if range.lo != range.hi || range.lo == 0.0 { return None; }
    let n = range.lo.abs();
    let bits = n.to_bits();
    let fraction = bits & ((1u64 << 52) - 1);
    (if bits >> 52 == 0 { fraction.is_power_of_two() } else { fraction == 0 }).then(|| constant(n))
}

fn value_quantum(rv: &RValue, quanta: &[i16], ranges: &[Option<Interval>]) -> i16 {
    match rv {
        RValue::Use(v) | RValue::Unary(UnOp::Neg, v) => quantum(v, quanta),
        RValue::Load(Place::Local(l)) => quanta[*l as usize],
        RValue::Cast { op: CastOp::IntToF64, val } => quantum(val, quanta).max(0),
        RValue::Binary(op, a, b) => {
            let a = quantum(a, quanta);
            match op {
                BinOp::Add | BinOp::Sub => a.min(quantum(b, quanta)),
                BinOp::Mul => (a + quantum(b, quanta)).clamp(FINEST, ZERO),
                BinOp::Div => power(b, ranges).map_or(FINEST, |b| (a - b).clamp(FINEST, ZERO)),
                _ => FINEST,
            }
        }
        RValue::Call { func: Callee::Runtime("ts_math_round"), .. } => 0,
        RValue::Call { func: Callee::Intrinsic(name, _), args } => match name.as_str() {
            "llvm.floor.f64" | "llvm.ceil.f64" | "llvm.trunc.f64" | "llvm.round.f64" | "llvm.roundeven.f64" => 0,
            "llvm.minimum.f64" | "llvm.maximum.f64" | "llvm.minnum.f64" | "llvm.maxnum.f64" => args.iter().map(|a| quantum(a, quanta)).min().unwrap_or(FINEST),
            "llvm.fabs.f64" | "llvm.copysign.f64" => args.first().map_or(FINEST, |a| quantum(a, quanta)),
            _ => FINEST,
        },
        _ => FINEST,
    }
}

fn excludes_negative_zero(value: &Operand, facts: &[bool]) -> bool {
    match value {
        Operand::Const(Const::Int(_)) => true,
        Operand::Const(Const::F64(bits)) => *bits != (-0.0f64).to_bits(),
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => facts[*l as usize],
        _ => false,
    }
}

fn value_no_negative_zero(rv: &RValue, facts: &[bool]) -> bool {
    match rv {
        RValue::Use(v) => excludes_negative_zero(v, facts),
        RValue::Load(Place::Local(l)) => facts[*l as usize],
        RValue::Cast { op: CastOp::IntToF64, .. } => true,
        // A sum can be negative zero only when both inputs are negative zero.
        // Exact nonzero sums of doubles are at least one subnormal unit.
        RValue::Binary(BinOp::Add, a, b) => excludes_negative_zero(a, facts) || excludes_negative_zero(b, facts),
        RValue::Call { func: Callee::Intrinsic(name, _), args } => match name.as_str() {
            "llvm.fabs.f64" => true,
            "llvm.floor.f64" => args.first().is_some_and(|a| excludes_negative_zero(a, facts)),
            _ => false,
        },
        _ => false,
    }
}

pub(super) struct Analysis {
    quanta: Vec<i16>,
    no_negative_zero: Vec<bool>,
    observed: Vec<bool>,
}

impl Analysis {
    pub(super) fn new(body: &Body, ranges: &[Option<Interval>]) -> Self {
        let eligible: Vec<_> = body.locals.iter().map(|l| l.ty.is_num() && !l.boxed && !l.cell && l.borrows.is_none()).collect();
        let mut quanta: Vec<_> = eligible.iter().map(|ok| if *ok { ZERO } else { FINEST }).collect();
        let mut no_negative_zero = eligible.clone();
        let mut fixed: Vec<_> = eligible.iter().map(|ok| !ok).collect();
        for &l in &body.params {
            let integer = eligible[l as usize] && body.locals[l as usize].repr == Repr::Int;
            quanta[l as usize] = if integer { 0 } else { FINEST };
            no_negative_zero[l as usize] = integer;
            fixed[l as usize] = true;
        }
        for l in uninitialised_reads(body) {
            quanta[l as usize] = FINEST;
            no_negative_zero[l as usize] = false;
            fixed[l as usize] = true;
        }
        let defs = wide::definitions(body);
        loop {
            let mut next = quanta.clone();
            let mut zeros = no_negative_zero.clone();
            for (l, defs) in defs.iter().enumerate() {
                if fixed[l] { continue; }
                for rv in defs {
                    let integer = body.locals[l].repr == Repr::Int;
                    let q = value_quantum(rv, &quanta, ranges);
                    next[l] = next[l].min(if integer { q.max(0) } else { q });
                    zeros[l] &= integer || value_no_negative_zero(rv, &no_negative_zero);
                }
            }
            if next == quanta && zeros == no_negative_zero { break; }
            quanta = next;
            no_negative_zero = zeros;
        }
        let mut observed = vec![false; body.locals.len()];
        let mut copies = Vec::new();
        for block in &body.blocks {
            for stmt in &block.stmts {
                if let StmtKind::Assign(Place::Local(to), rv) = &stmt.kind
                    && let Some(from) = source(rv)
                { copies.push((*to as usize, from as usize)); continue; }
                let add = match &stmt.kind {
                    StmtKind::Assign(Place::Local(_), RValue::Binary(BinOp::Add, a, b)) => Some((a, b)),
                    _ => None,
                };
                for l in crate::mir::statement_effects(&stmt.kind).0 {
                    let safe = add.is_some_and(|(a, b)| {
                        (a.local() != Some(l) || excludes_negative_zero(b, &no_negative_zero))
                            && (b.local() != Some(l) || excludes_negative_zero(a, &no_negative_zero))
                    });
                    observed[l as usize] |= !safe;
                }
            }
            for l in crate::mir::terminator_reads(&block.term) { observed[l as usize] = true; }
        }
        loop {
            let mut changed = false;
            for &(to, from) in &copies {
                if observed[to] && !observed[from] { observed[from] = true; changed = true; }
            }
            if !changed { break; }
        }
        Self { quanta, no_negative_zero, observed }
    }

    pub(super) fn lower(&self, body: &mut Body, rv: &RValue, dest: LocalId, ranges: &[Option<Interval>], out: &mut Vec<Stmt>, span: oxc_span::Span) -> Option<RValue> {
        let RValue::Call { func: Callee::Runtime("ts_math_round"), args } = rv else { return None; };
        let [arg] = args.as_slice() else { return None; };
        let range = operand(arg, ranges)?;
        let q = quantum(arg, &self.quanta);
        if q >= 0 { return Some(RValue::Use(arg.clone())); }
        if self.observed[dest as usize]
            && !(range.hi < -0.5 || (range.lo >= 0.0 && excludes_negative_zero(arg, &self.no_negative_zero)))
        { return None; }
        let limit = 2f64.powi(i32::from(53 + q.min(-1)));
        if range.lo.abs().max(range.hi.abs()) > limit - 0.5 { return None; }
        let sum = body.new_local(Ty::Num, Repr::F64, None);
        out.push(Stmt::new(StmtKind::Assign(Place::Local(sum), RValue::Binary(BinOp::Add, arg.clone(), Operand::Const(Const::F64(0.5f64.to_bits())))), span));
        Some(RValue::Call { func: Callee::Intrinsic("llvm.floor.f64".into(), "double"), args: vec![Operand::Copy(Place::Local(sum))] })
    }
}
