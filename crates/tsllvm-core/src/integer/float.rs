use super::*;

mod round;

#[derive(Clone, Copy, PartialEq)]
struct Interval {
    lo: f64,
    hi: f64,
}

impl Interval {
    fn new(lo: f64, hi: f64) -> Option<Self> {
        (lo.is_finite() && hi.is_finite() && lo <= hi).then_some(Self { lo, hi })
    }

    fn excludes_zero(self) -> bool { self.lo > 0.0 || self.hi < 0.0 }

    fn join(self, other: Self) -> Self {
        Self { lo: self.lo.min(other.lo), hi: self.hi.max(other.hi) }
    }

    fn intersect(self, other: Self) -> Option<Self> {
        Self::new(self.lo.max(other.lo), self.hi.min(other.hi))
    }
}

fn power_floor(value: f64) -> f64 {
    if value == 0.0 { return 0.0; }
    let bits = value.to_bits();
    f64::from_bits(if bits >> 52 == 0 { 1u64 << bits.ilog2() } else { bits & !((1u64 << 52) - 1) })
}

fn power_ceil(value: f64) -> f64 {
    let floor = power_floor(value);
    if floor == value { floor } else { floor * 2.0 }
}

fn rounded(lo: f64, hi: f64) -> Option<Interval> {
    Interval::new(lo, hi)?;
    // Power-of-two endpoints make the arithmetic domain finite, so cycles
    // converge without an iteration budget or a guessed loop bound.
    let lo = if lo < 0.0 { -power_ceil(-lo) } else { power_floor(lo) };
    let hi = if hi < 0.0 { -power_floor(-hi) } else { power_ceil(hi) };
    Interval::new(lo, hi)
}

fn operand(value: &Operand, ranges: &[Option<Interval>]) -> Option<Interval> {
    match value {
        Operand::Const(Const::Int(n)) => {
            let rounded = *n as f64;
            if rounded as i128 == *n as i128 { Interval::new(rounded, rounded) }
            else { Interval::new(rounded.next_down(), rounded.next_up()) }
        }
        Operand::Const(Const::F64(bits)) => {
            let n = f64::from_bits(*bits);
            Interval::new(n, n)
        }
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => ranges[*l as usize],
        _ => None,
    }
}

fn value(rv: &RValue, ranges: &[Option<Interval>]) -> Option<Interval> {
    match rv {
        RValue::Use(v) | RValue::Cast { op: CastOp::IntToF64, val: v } => operand(v, ranges),
        RValue::Load(Place::Local(l)) => ranges[*l as usize],
        RValue::Unary(UnOp::Neg, v) => {
            let v = operand(v, ranges)?;
            Interval::new(-v.hi, -v.lo)
        }
        RValue::Binary(op, a, b) => {
            let a = operand(a, ranges)?;
            let b = operand(b, ranges)?;
            match op {
                BinOp::Add => rounded((a.lo + b.lo).next_down(), (a.hi + b.hi).next_up()),
                BinOp::Sub => rounded((a.lo - b.hi).next_down(), (a.hi - b.lo).next_up()),
                BinOp::Mul | BinOp::Div => {
                    if *op == BinOp::Div && !b.excludes_zero() { return None; }
                    let mut lo = f64::INFINITY;
                    let mut hi = f64::NEG_INFINITY;
                    for a in [a.lo, a.hi] {
                        for b in [b.lo, b.hi] {
                            let n = if *op == BinOp::Mul { a * b } else { a / b };
                            if !n.is_finite() { return None; }
                            lo = lo.min(n);
                            hi = hi.max(n);
                        }
                    }
                    rounded(lo.next_down(), hi.next_up())
                }
                _ => None,
            }
        }
        RValue::Call { func: Callee::Intrinsic(name, _), args } => {
            match (name.as_str(), args.as_slice()) {
                ("llvm.minimum.f64" | "llvm.minnum.f64", [a, b]) => {
                    let a = operand(a, ranges)?;
                    let b = operand(b, ranges)?;
                    Interval::new(a.lo.min(b.lo), a.hi.min(b.hi))
                }
                ("llvm.maximum.f64" | "llvm.maxnum.f64", [a, b]) => {
                    let a = operand(a, ranges)?;
                    let b = operand(b, ranges)?;
                    Interval::new(a.lo.max(b.lo), a.hi.max(b.hi))
                }
                ("llvm.fabs.f64", [a]) => {
                    let a = operand(a, ranges)?;
                    Interval::new(if a.excludes_zero() { a.lo.abs().min(a.hi.abs()) } else { 0.0 }, a.lo.abs().max(a.hi.abs()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn bounds(body: &Body, returns: &storage::Returns) -> Vec<Option<Interval>> {
    let widths = storage::bounds(body, returns);
    let eligible: Vec<_> = body.locals.iter().map(|l| l.ty.is_num() && !l.boxed && !l.cell && l.borrows.is_none()).collect();
    let mut ranges: Vec<_> = body.locals.iter().enumerate().map(|(l, decl)| {
        if eligible[l] && decl.repr == Repr::Int {
            let (lo, hi) = widths[l].unwrap_or(storage::FULL).range();
            Interval::new(lo as f64, hi as f64)
        } else { None }
    }).collect();
    let mut fixed: Vec<_> = eligible.iter().map(|eligible| !eligible).collect();
    for &l in &body.params { fixed[l as usize] = true; }
    for l in uninitialised_reads(body) { fixed[l as usize] = true; ranges[l as usize] = None; }
    let defs = wide::definitions(body);
    loop {
        let mut next = ranges.clone();
        for (l, defs) in defs.iter().enumerate() {
            if fixed[l] || defs.is_empty() { continue; }
            let mut joined: Option<Interval> = None;
            for rv in defs {
                let Some(value) = value(rv, &ranges) else { joined = None; break; };
                if body.locals[l].repr == Repr::Int
                    && (value.lo <= i64::MIN as f64 || value.hi >= -(i64::MIN as f64)
                        || matches!(rv, RValue::Binary(BinOp::Div | BinOp::Rem, ..)))
                { joined = None; break; }
                joined = Some(joined.map_or(value, |old| old.join(value)));
            }
            if let Some(joined) = joined {
                next[l] = ranges[l].map_or(Some(joined), |old| old.intersect(joined).or(Some(old)));
            }
        }
        if next == ranges { return ranges; }
        ranges = next;
    }
}

pub(super) fn run(body: &mut Body, returns: &storage::Returns) {
    let wanted = |func: &Callee| matches!(func, Callee::Runtime("ts_math_round")) || matches!(func, Callee::Intrinsic(name, _) if matches!(name.as_str(), "llvm.minimum.f64" | "llvm.maximum.f64"));
    if !body.blocks.iter().any(|block| {
        block.stmts.iter().any(|stmt| match &stmt.kind {
            StmtKind::Assign(_, RValue::Call { func, .. }) | StmtKind::Eval(RValue::Call { func, .. }) => wanted(func),
            _ => false,
        }) || matches!(&block.term, Term::Call { func, .. } if wanted(func))
    }) { return; }
    let ranges = bounds(body, returns);
    let rounding = round::Analysis::new(body, &ranges);
    let change = |func: &mut Callee, args: &[Operand]| {
        let Callee::Intrinsic(name, _) = func else { return; };
        let replacement = match name.as_str() {
            "llvm.minimum.f64" => "llvm.minnum.f64",
            "llvm.maximum.f64" => "llvm.maxnum.f64",
            _ => return,
        };
        let [a, b] = args else { return; };
        if let (Some(a), Some(b)) = (operand(a, &ranges), operand(b, &ranges))
            && (a.excludes_zero() || b.excludes_zero())
        { *name = replacement.into(); }
    };
    for index in 0..body.blocks.len() {
        let mut out = Vec::new();
        for mut stmt in std::mem::take(&mut body.blocks[index].stmts) {
            if let StmtKind::Assign(Place::Local(dest), rv) = &mut stmt.kind
                && let Some(value) = rounding.lower(body, rv, *dest, &ranges, &mut out, stmt.span)
            { *rv = value; }
            if let StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) = &mut stmt.kind {
                change(func, args);
            }
            out.push(stmt);
        }
        body.blocks[index].stmts = out;
        if let Term::Call { func, args, .. } = &mut body.blocks[index].term { change(func, args); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_cancellation_keeps_bits_beyond_f64_precision() {
        for power in 53..63 {
            for offset in [-3i64, -1, 1, 3] {
                let base = 1i64 << power;
                for sign in [-1i64, 1] {
                    let a = Operand::Const(Const::Int(sign * base + offset));
                    let b = Operand::Const(Const::Int(sign * base));
                    let range = value(&RValue::Binary(BinOp::Sub, a, b), &[]).unwrap();
                    assert!(range.lo <= offset as f64 && range.hi >= offset as f64);
                }
            }
        }
    }
}
