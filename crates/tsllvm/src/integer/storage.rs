use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Width {
    pub bits: u8,
    pub signed: bool,
}

pub(super) const FULL: Width = Width { bits: 64, signed: true };
pub type Returns = HashMap<String, Width>;

impl Width {
    pub(super) fn range(self) -> (i128, i128) {
        if self.signed {
            let half = 1i128 << (self.bits - 1);
            (-half, half - 1)
        } else { (0, (1i128 << self.bits) - 1) }
    }

    pub(super) fn containing(lo: i128, hi: i128) -> Self {
        if lo < i64::MIN as i128 || hi > i64::MAX as i128 { return FULL; }
        let signed = lo < 0;
        let positive = if hi < 0 { 0 } else { 128 - hi.leading_zeros() };
        let negative = if signed { 128 - (!lo).leading_zeros() } else { 0 };
        let bits = (positive.max(negative) + u32::from(signed)).max(1) as u8;
        Self { bits, signed }
    }

    pub(super) fn join(self, other: Self) -> Self {
        let (a, b) = self.range();
        let (c, d) = other.range();
        Self::containing(a.min(c), b.max(d))
    }
}

pub(super) fn operand(value: &Operand, widths: &[Option<Width>]) -> Option<Width> {
    match value {
        Operand::Const(Const::Int(n)) => Some(Width::containing(*n as i128, *n as i128)),
        Operand::Const(Const::F64(bits)) => {
            let n = f64::from_bits(*bits);
            Some(if n.abs() < 9007199254740992.0 && n.trunc() == n { Width::containing(n as i128, n as i128) } else { FULL })
        }
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => widths[*l as usize],
        _ => Some(FULL),
    }
}

pub(super) fn value(rv: &RValue, widths: &[Option<Width>]) -> Option<Width> {
    let width = match rv {
        RValue::Use(v) => return operand(v, widths),
        RValue::Cast { op: CastOp::IntToF64, val } => return operand(val, widths),
        RValue::Load(Place::Local(l)) => return widths[*l as usize],
        RValue::Unary(UnOp::Trunc32, _) => Width { bits: 32, signed: true },
        RValue::Unary(UnOp::ToUint32, _) => Width { bits: 32, signed: false },
        RValue::Unary(UnOp::Neg, v) => {
            let (lo, hi) = operand(v, widths)?.range();
            Width::containing(-hi, -lo)
        }
        RValue::Unary(UnOp::BitNot, v) => {
            let (lo, hi) = operand(v, widths)?.range();
            Width::containing(!hi, !lo)
        }
        RValue::Binary(op, a, b) => {
            let a = operand(a, widths)?;
            let b = operand(b, widths)?;
            let (lo, hi) = a.range();
            let (left, right) = b.range();
            match op {
                BinOp::Add => Width::containing(lo + left, hi + right),
                BinOp::Sub => Width::containing(lo - right, hi - left),
                BinOp::Mul => {
                    let ends = [lo * left, lo * right, hi * left, hi * right];
                    Width::containing(*ends.iter().min().unwrap(), *ends.iter().max().unwrap())
                }
                BinOp::BitAnd if !a.signed || !b.signed => {
                    let bits = if a.signed { b.bits } else if b.signed { a.bits } else { a.bits.min(b.bits) };
                    Width { bits, signed: false }
                }
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => a.join(b),
                BinOp::Div => Width::containing(-lo.abs().max(hi.abs()), lo.abs().max(hi.abs())),
                BinOp::Rem => {
                    let magnitude = lo.abs().max(hi.abs()).min(left.abs().max(right.abs()).saturating_sub(1));
                    Width::containing(if lo < 0 { -magnitude } else { 0 }, if hi > 0 { magnitude } else { 0 })
                }
                _ => FULL,
            }
        }
        RValue::Integer { expr, signed, .. } if expr.width < 64 => Width { bits: expr.width as u8, signed: *signed },
        _ => FULL,
    };
    Some(width)
}

fn call_width(func: &Callee, returns: &Returns) -> Width {
    if let Callee::Static(name) = func { returns.get(name.trim_start_matches('@')).copied().unwrap_or(FULL) }
    else { FULL }
}

pub(super) fn bounds(body: &Body, returns: &Returns) -> Vec<Option<Width>> {
    let mut widths: Vec<Option<Width>> = body.locals.iter().map(|l| {
        if l.ty.is_num() && l.repr == Repr::Int && !l.boxed && !l.cell && l.borrows.is_none() { None }
        else { Some(FULL) }
    }).collect();
    for &l in &body.params { widths[l as usize] = Some(FULL); }
    for l in uninitialised_reads(body) { widths[l as usize] = Some(FULL); }
    for finish_cycles in [false, true] {
        if finish_cycles { for width in &mut widths { if width.is_none() { *width = Some(FULL); } } }
        loop {
            let mut next = widths.clone();
            for block in &body.blocks {
                for stmt in &block.stmts {
                    if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind
                        && let Some(width) = if let RValue::Call { func, .. } = rv { Some(call_width(func, returns)) } else { value(rv, &widths) }
                    {
                        next[*l as usize] = Some(next[*l as usize].map_or(width, |old| old.join(width)));
                    }
                }
                if let Some(l) = crate::rc::terminator_writes(&block.term) {
                    let width = if let Term::Call { func, .. } = &block.term { call_width(func, returns) } else { FULL };
                    next[l as usize] = Some(next[l as usize].map_or(width, |old| old.join(width)));
                }
            }
            if next == widths { break; }
            widths = next;
        }
    }
    widths
}

pub fn returns(bodies: &[Body]) -> Returns {
    let mut returns: Returns = bodies.iter().filter(|b| b.ret.0.is_num() && b.ret.1 == Repr::Int && !b.returns_bits)
        .map(|b| (b.name.clone(), FULL)).collect();
    loop {
        let mut next = returns.clone();
        for body in bodies.iter().filter(|b| returns.contains_key(&b.name)) {
            let widths = bounds(body, &returns);
            let mut result: Option<Width> = None;
            for block in &body.blocks {
                if let Term::Return(value) = &block.term {
                    let width = value.as_ref().and_then(|v| operand(v, &widths)).unwrap_or(FULL);
                    result = Some(result.map_or(width, |old| old.join(width)));
                }
            }
            next.insert(body.name.clone(), result.unwrap_or(FULL));
        }
        if next == returns { return returns; }
        returns = next;
    }
}

pub fn locals(body: &Body, returns: &Returns) -> Vec<Option<Width>> {
    bounds(body, returns).into_iter().map(|width| {
        width.filter(|w| w.bits <= 32).map(|w| Width {
            bits: if w.bits <= 8 { 8 } else if w.bits <= 16 { 16 } else { 32 },
            signed: w.signed,
        })
    }).collect()
}
