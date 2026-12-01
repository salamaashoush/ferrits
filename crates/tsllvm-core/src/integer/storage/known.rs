use super::*;

#[derive(Clone, Copy, Default)]
struct Bits {
    zero: u128,
    one: u128,
}

fn mask(width: u32) -> u128 {
    u128::MAX >> (128 - width)
}

fn physical(width: u32) -> u32 { if width > 64 { 128 } else { width } }

impl Bits {
    fn constant(value: u128) -> Self { Self { zero: !value, one: value } }

    fn resize(self, from: u32, to: u32) -> Self {
        let kept = mask(from.min(to));
        Self { zero: (self.zero & kept) | !kept, one: self.one & kept }
    }

    fn right(self, count: u32, width: u32, arithmetic: bool) -> Self {
        let high = mask(width) ^ mask(width - count);
        let sign = 1u128 << (width - 1);
        let zero = (self.zero & mask(width)) >> count;
        let one = (self.one & mask(width)) >> count;
        Self {
            zero: zero | if !arithmetic || self.zero & sign != 0 { high } else { 0 },
            one: one | if arithmetic && self.one & sign != 0 { high } else { 0 },
        }
    }
}

fn argument(arg: &Operand, widths: &[Option<Width>]) -> Option<Bits> {
    if let Operand::Const(Const::Int(value)) = arg {
        return Some(Bits::constant(u128::from(*value as u64)));
    }
    let width = operand(arg, widths)?;
    Some(Bits { zero: if width.signed { !mask(64) } else { !mask(u32::from(width.bits)) }, one: 0 })
}

fn expression(expr: &IntegerExpr, args: &[Operand], widths: &[Option<Width>]) -> Option<Bits> {
    let width = physical(expr.width);
    let bits = match &expr.op {
        IntegerOp::Words { low, high } => {
            let low = argument(&args[*low], widths)?;
            if let Some(high) = high {
                let high = argument(&args[*high], widths)?;
                Bits { zero: (low.zero & mask(64)) | (high.zero << 64), one: (low.one & mask(64)) | (high.one << 64) }
            } else { low.resize(64, width) }
        }
        IntegerOp::Truncate(value) => expression(value, args, widths)?.resize(physical(value.width), width),
        IntegerOp::Shift { right, value } => {
            let from = physical(value.width);
            let count = right.unsigned_abs();
            if count >= u64::from(from) { Bits::constant(0) }
            else {
                let bits = expression(value, args, widths)?;
                let count = count as u32;
                let shifted = if *right >= 0 { bits.right(count, from, false) }
                else { Bits { zero: (bits.zero << count) | ((1u128 << count) - 1), one: bits.one << count } };
                shifted.resize(from, width)
            }
        }
        IntegerOp::ArithmeticShift { right, value } if *right < width => {
            expression(value, args, widths)?.right(*right, width, true)
        }
        IntegerOp::Binary(op @ (BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor), a, b) => {
            let a = expression(a, args, widths)?;
            let b = expression(b, args, widths)?;
            match op {
                BinOp::BitAnd => Bits { zero: a.zero | b.zero, one: a.one & b.one },
                BinOp::BitOr => Bits { zero: a.zero & b.zero, one: a.one | b.one },
                BinOp::BitXor => Bits { zero: (a.zero & b.zero) | (a.one & b.one), one: (a.zero & b.one) | (a.one & b.zero) },
                _ => unreachable!(),
            }
        }
        IntegerOp::Unary { negate: false, value } => {
            let bits = expression(value, args, widths)?;
            Bits { zero: bits.one, one: bits.zero }
        }
        _ => Bits::default(),
    };
    Some(bits.resize(width, width))
}

pub(super) fn width(expr: &IntegerExpr, args: &[Operand], signed: bool, widths: &[Option<Width>]) -> Option<Width> {
    let bits = expression(expr, args, widths)?;
    let base = if expr.width < 64 { Width { bits: expr.width as u8, signed } } else { FULL };
    let sign = 1u128 << (expr.width.min(64) - 1);
    let nonnegative = if expr.width < 64 { !signed || bits.zero & sign != 0 }
        else { bits.zero & (1u128 << 63) != 0 };
    if nonnegative {
        let possible = (!bits.zero & mask(expr.width.min(64))) as u64;
        return Some(Width { bits: (64 - possible.leading_zeros()).max(1) as u8, signed: false });
    }
    Some(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains(bits: Bits, value: u128, width: u32) {
        assert_eq!(bits.zero & value & mask(width), 0);
        assert_eq!(bits.one & !value & mask(width), 0);
    }

    #[test]
    fn shifts_preserve_known_bits_exhaustively() {
        for width in 1..=8 {
            for value in 0..1u128 << width {
                for count in 0..width {
                    let bits = Bits::constant(value).resize(width, width);
                    contains(bits.right(count, width, false), value >> count, width);
                    let signed = ((value << (128 - width)) as i128) >> (128 - width);
                    contains(bits.right(count, width, true), (signed >> count) as u128, width);
                }
            }
        }
    }

    #[test]
    fn signed_narrow_results_are_not_zero_extended() {
        for size in 1..=8 {
            let expr = IntegerExpr { width: size, op: IntegerOp::Words { low: 0, high: None } };
            for value in 0..1i64 << size {
                let args = [Operand::Const(Const::Int(value))];
                for signed in [false, true] {
                    let bound = width(&expr, &args, signed, &[]).unwrap();
                    let actual = if signed { ((value << (64 - size)) >> (64 - size)) as i128 } else { i128::from(value) };
                    let (lo, hi) = bound.range();
                    assert!((lo..=hi).contains(&actual), "{size} {value} {signed}");
                }
            }
        }
    }

    #[test]
    fn wide_words_keep_high_limb_and_arithmetic_sign() {
        let words = IntegerExpr { width: 128, op: IntegerOp::Words { low: 0, high: Some(1) } };
        for low in [0, 1, -1, i64::MIN, i64::MAX] {
            for high in [0, 1, -1, i64::MIN, i64::MAX] {
                let args = [Operand::Const(Const::Int(low)), Operand::Const(Const::Int(high))];
                let value = u128::from(low as u64) | (u128::from(high as u64) << 64);
                for right in [0, 1, 41, 63, 64, 65, 127] {
                    let expr = IntegerExpr { width: 128, op: IntegerOp::ArithmeticShift { right, value: Box::new(words.clone()) } };
                    contains(expression(&expr, &args, &[]).unwrap(), ((value as i128) >> right) as u128, 128);
                }
            }
        }
    }
}
