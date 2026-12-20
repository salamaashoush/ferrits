use num_bigint::{BigInt, Sign};
use num_traits::{FromPrimitive, ToPrimitive};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::ty::Ty;

mod globals;

pub fn globals(bodies: &mut [Body], strings: &mut Vec<String>, ptr_bytes: u64) {
    globals::run(bodies, strings, ptr_bytes);
    promote_static_closures(bodies);
    cse_pure_reads(bodies, strings, ptr_bytes);
}

#[cfg(test)]
mod tests;

const MAX_BITS: u64 = 1 << 20;

#[derive(Clone, PartialEq)]
enum Value {
    Int(i64),
    Float(u64),
    Bool(bool),
    Big(BigInt),
    Str(String),
}

#[derive(Clone, PartialEq)]
enum Fact { Unseen, Known(Value), Unknown }

impl Fact {
    fn merge(&mut self, other: Fact) -> bool {
        let next = match (&*self, other) {
            (_, Fact::Unseen) | (Fact::Unknown, _) => return false,
            (Fact::Unseen, value) => value,
            (Fact::Known(a), Fact::Known(b)) if *a == b => return false,
            _ => Fact::Unknown,
        };
        *self = next;
        true
    }
}

type Answer = Result<Value, Fact>;

fn discardable(rv: &RValue) -> bool {
    let scalar = |o: &Operand| matches!(o, Operand::Const(_) | Operand::Copy(Place::Local(_)) | Operand::Move(Place::Local(_)));
    match rv {
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Cast { val: o, .. }
        | RValue::Len(o)
        | RValue::SumNew { value: o, .. }
        | RValue::SumTag(o)
        | RValue::SumGet { value: o, .. }
        | RValue::SumRetag { value: o, .. }
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::IfaceNew { value: o, .. }
        | RValue::ToBits(o) => scalar(o),
        RValue::Load(Place::Local(_) | Place::Field { .. }) => true,
        RValue::Binary(op, a, b) => *op != BinOp::Concat && scalar(a) && scalar(b),
        RValue::Integer { args, .. }
        | RValue::Array { items: args, .. }
        | RValue::Call { func: Callee::Intrinsic(..), args } => args.iter().all(scalar),
        RValue::Call { func: Callee::Runtime(name), args } => {
            (crate::rt::find(name).is_some_and(|r| {
                r.flags.has(crate::rt::Flag::PURE) && !r.flags.has(crate::rt::Flag::LOOP)
            }) || matches!(*name, "ts_array_own_rest" | "ts_array_lend"))
                && args.iter().all(scalar)
        }
        RValue::Call { func: Callee::Native(sig), args } => {
            (sig.flags.has(crate::ty::NativeFlags::PURE)
                || sig.flags.has(crate::ty::NativeFlags::READONLY))
                && !sig.unwinds()
                && args.iter().all(scalar)
        }
        RValue::Tuple { items, length, .. } => scalar(length) && items.iter().all(scalar),
        RValue::Object { fields, spread, .. } => spread.is_empty() && fields.iter().all(scalar),
        RValue::Closure {
            env,
            kind: ClosureKind::Static | ClosureKind::Fresh | ClosureKind::Adapter,
            ..
        } => env.iter().all(scalar),
        _ => false,
    }
}

fn operand(o: &Operand, facts: &[Fact], strings: &[String]) -> Answer {
    match o {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => match &facts[*l as usize] {
            Fact::Known(value) => Ok(value.clone()),
            fact => Err(fact.clone()),
        },
        Operand::Const(Const::Int(v)) => Ok(Value::Int(*v)),
        Operand::Const(Const::F64(v)) => Ok(Value::Float(*v)),
        Operand::Const(Const::Bool(v)) => Ok(Value::Bool(*v)),
        Operand::Const(Const::Str(v)) => Ok(Value::Str(strings[*v as usize].clone())),
        _ => Err(Fact::Unknown),
    }
}

fn int(v: Value) -> Result<i64, Fact> {
    if let Value::Int(v) = v { Ok(v) } else { Err(Fact::Unknown) }
}

fn big(v: Value) -> Result<BigInt, Fact> {
    if let Value::Big(v) = v { Ok(v) } else { Err(Fact::Unknown) }
}

fn mask(bits: u32) -> u128 { if bits == 128 { u128::MAX } else { (1u128 << bits) - 1 } }

fn integer(expr: &IntegerExpr, args: &[u64]) -> Result<u128, Fact> {
    let result = match &expr.op {
        IntegerOp::Words { low, high } => u128::from(args[*low]) | high.map_or(0, |h| u128::from(args[h]) << 64),
        IntegerOp::Binary(op, a, b) => {
            let (a, b) = (integer(a, args)?, integer(b, args)?);
            match op {
                BinOp::Add => a.wrapping_add(b), BinOp::Sub => a.wrapping_sub(b), BinOp::Mul => a.wrapping_mul(b),
                BinOp::BitAnd => a & b, BinOp::BitOr => a | b, BinOp::BitXor => a ^ b,
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let shift = 128 - expr.width;
                    let a = ((a << shift) as i128) >> shift;
                    let b = ((b << shift) as i128) >> shift;
                    u128::from(match op {
                        BinOp::Eq => a == b, BinOp::Ne => a != b,
                        BinOp::Lt => a < b, BinOp::Le => a <= b,
                        BinOp::Gt => a > b, BinOp::Ge => a >= b,
                        _ => unreachable!(),
                    })
                }
                BinOp::Div | BinOp::Rem => {
                    let shift = 128 - expr.width;
                    let a = ((a << shift) as i128) >> shift;
                    let b = ((b << shift) as i128) >> shift;
                    if a == i128::MIN >> shift && b == -1 { return Err(Fact::Unknown); }
                    if *op == BinOp::Div { a.checked_div(b) } else { a.checked_rem(b) }
                        .ok_or(Fact::Unknown)? as u128
                }
                _ => unreachable!(),
            }
        }
        IntegerOp::UnsignedDivision { remainder, dividend, divisor } => {
            let dividend = integer(dividend, args)?;
            let divisor = integer(divisor, args)?;
            if *remainder { dividend.checked_rem(divisor) } else { dividend.checked_div(divisor) }
                .ok_or(Fact::Unknown)?
        }
        IntegerOp::WordDivision { signed, remainder, dividend, divisor } => {
            let dividend = integer(dividend, args)?;
            let divisor = integer(divisor, args)?;
            if *signed {
                let (dividend, divisor) = (dividend as i128, divisor as u64 as i64 as i128);
                if *remainder { dividend.checked_rem(divisor) } else { dividend.checked_div(divisor) }
                    .ok_or(Fact::Unknown)? as u128
            } else {
                if *remainder { dividend.checked_rem(divisor) } else { dividend.checked_div(divisor) }
                    .ok_or(Fact::Unknown)?
            }
        }
        IntegerOp::Unary { negate, value } => {
            let value = integer(value, args)?;
            if *negate { value.wrapping_neg() } else { !value }
        }
        IntegerOp::Shift { right, value } => {
            let value = integer(value, args)?;
            let shift = right.unsigned_abs();
            if shift >= 128 { 0 } else if *right >= 0 { value >> shift } else { value << shift }
        }
        IntegerOp::ArithmeticShift { right, value } => {
            let bits = value.width;
            let value = integer(value, args)?;
            let signed = ((value << (128 - bits)) as i128) >> (128 - bits);
            (signed >> right) as u128
        }
        IntegerOp::DynamicShift { right, value, count } => {
            let value = integer(value, args)?;
            let count_bits = count.width;
            let count = integer(count, args)?;
            let count = ((count << (128 - count_bits)) as i128) >> (128 - count_bits);
            let magnitude = count.unsigned_abs();
            if *right != (count < 0) {
                let signed = ((value << (128 - expr.width)) as i128) >> (128 - expr.width);
                (signed >> magnitude.min(u128::from(expr.width - 1))) as u128
            } else if magnitude >= u128::from(expr.width) { 0 }
            else { value << magnitude }
        }
        IntegerOp::Truncate(value) => integer(value, args)?,
    };
    Ok(result & mask(expr.width))
}

pub(crate) fn parse_bigint(text: &str) -> Option<BigInt> {
    let text = text.replace('_', "");
    let (negative, digits) = text.strip_prefix('-').map_or((false, text.as_str()), |s| (true, s));
    let (radix, digits) = match digits.get(..2) {
        Some("0x" | "0X") => (16, &digits[2..]),
        Some("0o" | "0O") => (8, &digits[2..]),
        Some("0b" | "0B") => (2, &digits[2..]),
        _ => (10, digits),
    };
    let value = BigInt::parse_bytes(digits.as_bytes(), radix)?;
    Some(if negative { -value } else { value })
}

fn runtime(name: &str, args: &[Operand], facts: &[Fact], strings: &[String]) -> Answer {
    let arg = |i| operand(&args[i], facts, strings);
    // Two strings the compiler already has are equal or not here: an `in`
    // over a constant key wrote one test a name of the prototype it asks.
    if name == "ts_str_eq" {
        let (Value::Str(a), Value::Str(b)) = (arg(0)?, arg(1)?) else { return Err(Fact::Unknown) };
        return Ok(Value::Bool(a == b));
    }
    let value = match name {
        "ts_bigint_literal" => {
            let Value::Str(text) = arg(1)? else { return Err(Fact::Unknown) };
            parse_bigint(&text).ok_or(Fact::Unknown)?
        }
        "ts_bigint_from_i64" => BigInt::from(int(arg(0)?)?),
        "ts_bigint_from_i128_words" => (BigInt::from(int(arg(1)?)?) << 64) | BigInt::from(int(arg(0)?)? as u64),
        "ts_bigint_from_u64" => BigInt::from(int(arg(0)?)? as u64),
        "ts_bigint_from_f64" => {
            let Value::Float(bits) = arg(0)? else { return Err(Fact::Unknown) };
            let value = f64::from_bits(bits);
            if !value.is_finite() || value.fract() != 0.0 { return Err(Fact::Unknown); }
            BigInt::from_f64(value).ok_or(Fact::Unknown)?
        }
        "ts_bigint_word" | "ts_bigint_to_i64_wrap" => {
            let value = big(arg(0)?)?;
            let index = if name == "ts_bigint_word" { int(arg(1)?)? } else { 0 };
            if index < 0 || index as u64 > MAX_BITS / 64 { return Err(Fact::Unknown); }
            let low = (value >> (index as u64 * 64)) & BigInt::from(u64::MAX);
            return Ok(Value::Int(low.to_u64().ok_or(Fact::Unknown)? as i64));
        }
        "ts_bigint_neg" => -big(arg(0)?)?,
        "ts_bigint_not" => !big(arg(0)?)?,
        "ts_bigint_add" | "ts_bigint_sub" | "ts_bigint_mul" | "ts_bigint_div" | "ts_bigint_rem"
        | "ts_bigint_and" | "ts_bigint_or" | "ts_bigint_xor" | "ts_bigint_shl" | "ts_bigint_shr"
        | "ts_bigint_cmp" => {
            let (a, b) = (big(arg(0)?)?, big(arg(1)?)?);
            match name {
                "ts_bigint_add" => a + b, "ts_bigint_sub" => a - b,
                "ts_bigint_mul" if a.bits().saturating_add(b.bits()) <= MAX_BITS => a * b,
                "ts_bigint_div" if b.sign() != Sign::NoSign => a / b,
                "ts_bigint_rem" if b.sign() != Sign::NoSign => a % b,
                "ts_bigint_and" => a & b, "ts_bigint_or" => a | b, "ts_bigint_xor" => a ^ b,
                "ts_bigint_cmp" => return Ok(Value::Int(match a.cmp(&b) {
                    std::cmp::Ordering::Less => -1, std::cmp::Ordering::Equal => 0, std::cmp::Ordering::Greater => 1,
                })),
                "ts_bigint_shl" | "ts_bigint_shr" => {
                    let count = b.to_i64().ok_or(Fact::Unknown)?;
                    let left = (name == "ts_bigint_shl") == (count >= 0);
                    let count = count.unsigned_abs();
                    if count > MAX_BITS || (left && a.bits().saturating_add(count) > MAX_BITS) { return Err(Fact::Unknown); }
                    if left { a << count } else { a >> count }
                }
                _ => return Err(Fact::Unknown),
            }
        }
        _ => return Err(Fact::Unknown),
    };
    if value.bits() > MAX_BITS { Err(Fact::Unknown) } else { Ok(Value::Big(value)) }
}

#[derive(Clone, Copy)]
pub(crate) enum SumConst<'a> {
    Int(i64),
    F64(u64),
    Bool(bool),
    Str(&'a str),
}

fn sum_const_as_f64(v: SumConst<'_>) -> Option<f64> {
    match v {
        SumConst::F64(bits) => Some(f64::from_bits(bits)),
        SumConst::Int(n) => Some(n as f64),
        _ => None,
    }
}

fn valid_prim_sum(slot: crate::ty::SumSlot, val: SumConst<'_>) -> bool {
    matches!(
        (slot, val),
        (crate::ty::SumSlot::Box, SumConst::Int(_) | SumConst::F64(_))
            | (crate::ty::SumSlot::Ptr, SumConst::Str(_))
            | (crate::ty::SumSlot::Bool, SumConst::Bool(_))
    )
}

pub(crate) fn eval_const_sum_eq(
    a: (u8, crate::ty::SumSlot, SumConst<'_>),
    b: (u8, crate::ty::SumSlot, SumConst<'_>),
    sa: i64,
    sb: i64,
    mode: i64,
) -> Option<bool> {
    if !valid_prim_sum(a.1, a.2) || !valid_prim_sum(b.1, b.2) {
        return None;
    }
    let ka = (sa >> (4 * a.0 as i64)) & 15;
    let kb = (sb >> (4 * b.0 as i64)) & 15;
    // Only fold primitive sum kinds (WORD=0, STR=1, NUM=2).
    if ka > 2 || kb > 2 {
        return None;
    }
    if ka != kb {
        return Some(false);
    }
    match ka {
        1 => {
            let (SumConst::Str(sa_str), SumConst::Str(sb_str)) = (a.2, b.2) else {
                return None;
            };
            Some(sa_str == sb_str)
        }
        2 => {
            let (p, q) = (sum_const_as_f64(a.2)?, sum_const_as_f64(b.2)?);
            Some(if mode == 2 {
                p.to_bits() == q.to_bits() || (p.is_nan() && q.is_nan())
            } else {
                p == q || (mode != 0 && p.is_nan() && q.is_nan())
            })
        }
        0 => match (a.1, b.1, a.2, b.2) {
            (crate::ty::SumSlot::Bool, crate::ty::SumSlot::Bool, SumConst::Bool(pa), SumConst::Bool(pb)) => {
                Some(pa == pb)
            }
            _ => None,
        },
        _ => None,
    }
}

fn value_as_sum_const(v: &Value) -> Option<SumConst<'_>> {
    match v {
        Value::Int(n) => Some(SumConst::Int(*n)),
        Value::Float(bits) => Some(SumConst::F64(*bits)),
        Value::Bool(b) => Some(SumConst::Bool(*b)),
        Value::Str(s) => Some(SumConst::Str(s.as_str())),
        Value::Big(_) => None,
    }
}

#[derive(Clone)]
struct SumDef {
    tag: u8,
    slot: crate::ty::SumSlot,
    desc: Option<Ty>,
    val: Operand,
    src: Option<LocalId>,
}

fn sum_def_of<'a>(op: &Operand, sum_defs: &'a [Option<SumDef>]) -> Option<&'a SumDef> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            sum_defs[*l as usize].as_ref()
        }
        _ => None,
    }
}

fn runtime_with_sums(
    name: &str,
    args: &[Operand],
    facts: &[Fact],
    sum_defs: &[Option<SumDef>],
    strings: &[String],
) -> Answer {
    match (name, args) {
        ("ts_sum_eq", [a, b, sa, sb, mode]) => {
            let (Some(da), Some(db)) = (sum_def_of(a, sum_defs), sum_def_of(b, sum_defs)) else {
                return Err(Fact::Unknown);
            };
            if da.desc.is_some() || db.desc.is_some() {
                return Err(Fact::Unknown);
            }
            let va = operand(&da.val, facts, strings)?;
            let vb = operand(&db.val, facts, strings)?;
            let sa = int(operand(sa, facts, strings)?)?;
            let sb = int(operand(sb, facts, strings)?)?;
            let mode = int(operand(mode, facts, strings)?)?;
            let (Some(ca), Some(cb)) = (value_as_sum_const(&va), value_as_sum_const(&vb)) else {
                return Err(Fact::Unknown);
            };
            eval_const_sum_eq((da.tag, da.slot, ca), (db.tag, db.slot, cb), sa, sb, mode)
                .map(Value::Bool)
                .ok_or(Fact::Unknown)
        }
        ("ts_sum_eq_num", [u, d, tag]) => {
            let Some(du) = sum_def_of(u, sum_defs) else {
                return Err(Fact::Unknown);
            };
            let tag = int(operand(tag, facts, strings)?)?;
            if du.tag as i64 != tag {
                return Ok(Value::Bool(false));
            }
            if du.desc.is_some() || du.slot != crate::ty::SumSlot::Box {
                return Err(Fact::Unknown);
            }
            let vu = operand(&du.val, facts, strings)?;
            let vd = operand(d, facts, strings)?;
            let (Some(cu), Some(cd)) = (value_as_sum_const(&vu), value_as_sum_const(&vd)) else {
                return Err(Fact::Unknown);
            };
            let (Some(p), Some(q)) = (sum_const_as_f64(cu), sum_const_as_f64(cd)) else {
                return Err(Fact::Unknown);
            };
            Ok(Value::Bool(p == q))
        }
        ("ts_sum_eq_str", [u, s, tag]) => {
            let Some(du) = sum_def_of(u, sum_defs) else {
                return Err(Fact::Unknown);
            };
            let tag = int(operand(tag, facts, strings)?)?;
            let Value::Str(ss) = operand(s, facts, strings)? else {
                return Err(Fact::Unknown);
            };
            if du.tag as i64 != tag {
                return Ok(Value::Bool(false));
            }
            if du.desc.is_some() || du.slot != crate::ty::SumSlot::Ptr {
                return Err(Fact::Unknown);
            }
            let Value::Str(su) = operand(&du.val, facts, strings)? else {
                return Err(Fact::Unknown);
            };
            Ok(Value::Bool(su == ss))
        }
        _ => runtime(name, args, facts, strings),
    }
}

fn evaluate_with_sums(
    rv: &RValue,
    facts: &[Fact],
    sum_defs: &[Option<SumDef>],
    strings: &[String],
) -> Answer {
    match rv {
        RValue::SumTag(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) => {
            match &sum_defs[*l as usize] {
                Some(def) => Ok(Value::Int(def.tag as i64)),
                None => Err(Fact::Unknown),
            }
        }
        RValue::SumGet {
            value: Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
            slot,
            ..
        } => match &sum_defs[*l as usize] {
            Some(def) if def.slot == *slot => operand(&def.val, facts, strings),
            _ => Err(Fact::Unknown),
        },
        RValue::DescIs {
            value: Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
            ask,
            tag,
        } => match &sum_defs[*l as usize] {
            Some(def) if def.tag != *tag => Ok(Value::Bool(false)),
            Some(SumDef { desc: Some(desc), .. }) => match ask {
                DescAsk::Exact(want) if !matches!(desc, Ty::Class(_)) => Ok(Value::Bool(desc == want)),
                DescAsk::Word(word)
                    if matches!(
                        desc,
                        Ty::Class(_)
                            | Ty::Shape(_)
                            | Ty::Array(_)
                            | Ty::Tuple(_)
                            | Ty::Map(..)
                            | Ty::Set(_)
                            | Ty::TypedArray(_)
                    ) =>
                {
                    Ok(Value::Bool(*word == "object"))
                }
                DescAsk::Word(word) if matches!(desc, Ty::Fn(_)) => Ok(Value::Bool(*word == "function")),
                _ => Err(Fact::Unknown),
            },
            _ => Err(Fact::Unknown),
        },
        RValue::Call { func: Callee::Runtime(name), args } => {
            runtime_with_sums(name, args, facts, sum_defs, strings)
        }
        _ => evaluate(rv, facts, strings),
    }
}

fn evaluate(rv: &RValue, facts: &[Fact], strings: &[String]) -> Answer {
    match rv {
        RValue::Use(value) => operand(value, facts, strings),
        RValue::Load(Place::Local(l)) => operand(&Operand::Copy(Place::Local(*l)), facts, strings),
        RValue::Call { func: Callee::Runtime(name), args } => runtime(name, args, facts, strings),
        RValue::Integer { expr, args, signed } => {
            let args: Result<Vec<u64>, Fact> = args.iter().map(|a| int(operand(a, facts, strings)?).map(|n| n as u64)).collect();
            let value = integer(expr, &args?)? as u64;
            let value = if *signed && expr.width < 64 { ((value << (64 - expr.width)) as i64) >> (64 - expr.width) } else { value as i64 };
            Ok(Value::Int(value))
        }
        RValue::Cast { op: CastOp::IntToF64, val } => Ok(Value::Float((int(operand(val, facts, strings)?)? as f64).to_bits())),
        RValue::Cast { op: CastOp::F64ToInt, val } => {
            let Value::Float(bits) = operand(val, facts, strings)? else { return Err(Fact::Unknown) };
            let v = f64::from_bits(bits);
            if v.is_finite()
                && v.fract() == 0.0
                && ((-(1i64 << 53)) as f64..=(1i64 << 53) as f64).contains(&v)
            {
                Ok(Value::Int(v as i64))
            } else {
                Err(Fact::Unknown)
            }
        }
        RValue::Unary(UnOp::Not, val) => match operand(val, facts, strings)? {
            Value::Bool(b) => Ok(Value::Bool(!b)),
            _ => Err(Fact::Unknown),
        },
        RValue::Binary(op, a, b) => match (operand(a, facts, strings)?, operand(b, facts, strings)?) {
            (Value::Int(a), Value::Int(b)) => {
                let value = match op {
                    BinOp::Add => a.checked_add(b), BinOp::Sub => a.checked_sub(b), BinOp::Mul => a.checked_mul(b),
                    BinOp::Div => a.checked_div(b), BinOp::Rem => a.checked_rem(b),
                    BinOp::BitAnd => Some(a & b), BinOp::BitOr => Some(a | b), BinOp::BitXor => Some(a ^ b),
                    BinOp::Shl if (0..64).contains(&b) => Some(a.wrapping_shl(b as u32)),
                    BinOp::Shr if (0..64).contains(&b) => Some(a >> b),
                    BinOp::UShr if (0..64).contains(&b) => Some(((a as u64) >> b) as i64),
                    BinOp::Eq => return Ok(Value::Bool(a == b)), BinOp::Ne => return Ok(Value::Bool(a != b)),
                    BinOp::Lt => return Ok(Value::Bool(a < b)), BinOp::Le => return Ok(Value::Bool(a <= b)),
                    BinOp::Gt => return Ok(Value::Bool(a > b)), BinOp::Ge => return Ok(Value::Bool(a >= b)),
                    _ => None,
                };
                value.map(Value::Int).ok_or(Fact::Unknown)
            }
            (Value::Float(a), Value::Float(b)) => {
                let (a, b) = (f64::from_bits(a), f64::from_bits(b));
                match op {
                    BinOp::Eq => Ok(Value::Bool(a == b)),
                    BinOp::Ne => Ok(Value::Bool(a != b)),
                    BinOp::Lt => Ok(Value::Bool(a < b)),
                    BinOp::Le => Ok(Value::Bool(a <= b)),
                    BinOp::Gt => Ok(Value::Bool(a > b)),
                    BinOp::Ge => Ok(Value::Bool(a >= b)),
                    _ => Err(Fact::Unknown),
                }
            }
            (Value::Bool(a), Value::Bool(b)) => match op {
                BinOp::BitAnd => Ok(Value::Bool(a && b)),
                BinOp::BitOr => Ok(Value::Bool(a || b)),
                BinOp::BitXor => Ok(Value::Bool(a ^ b)),
                BinOp::Eq => Ok(Value::Bool(a == b)),
                BinOp::Ne => Ok(Value::Bool(a != b)),
                _ => Err(Fact::Unknown),
            },
            (Value::Str(a), Value::Str(b)) => match op {
                BinOp::Eq => Ok(Value::Bool(a == b)),
                BinOp::Ne => Ok(Value::Bool(a != b)),
                _ => Err(Fact::Unknown),
            },
            _ => Err(Fact::Unknown),
        },
        _ => Err(Fact::Unknown),
    }
}

fn emit(value: Value, strings: &mut Vec<String>, ptr_bytes: u64) -> RValue {
    let constant = match value {
        Value::Int(value) => Const::Int(value),
        Value::Float(value) => Const::F64(value),
        Value::Bool(value) => Const::Bool(value),
        Value::Big(value) => {
            if let Some(value) = value.to_i64()
                && (-(1i64 << (ptr_bytes * 8 - 2))..(1i64 << (ptr_bytes * 8 - 2))).contains(&value)
            {
                return RValue::Call { func: Callee::Runtime("ts_bigint_from_i64"), args: vec![Operand::Const(Const::Int(value))] };
            }
            let digits = value.to_string();
            let index = strings.iter().position(|s| *s == digits).unwrap_or_else(|| { strings.push(digits); strings.len() - 1 }) as u32;
            return RValue::Call { func: Callee::Runtime("ts_bigint_literal"), args: vec![Operand::Const(Const::BigIntSlot(index)), Operand::Const(Const::Str(index))] };
        }
        Value::Str(value) => {
            let index = strings.iter().position(|s| *s == value).unwrap_or_else(|| { strings.push(value); strings.len() - 1 });
            Const::Str(index as u32)
        }
    };
    RValue::Use(Operand::Const(constant))
}

pub fn run(body: &mut Body, strings: &mut Vec<String>, ptr_bytes: u64) {
    let uninit = uninitialised_reads(body);
    let mut facts = vec![Fact::Unseen; body.locals.len()];
    for &p in &body.params { facts[p as usize] = Fact::Unknown; }
    for &l in &uninit { facts[l as usize] = Fact::Unknown; }

    // Track single-definition `SumNew` tags/descriptors/sources so `SumTag`,
    // `DescIs`, and `SumGet` over freshly-boxed values fold without a runtime
    // tag check or intermediate boxing layer.
    let mut def_count = vec![0u32; body.locals.len()];
    let mut non_entry_undef_def: Vec<Option<(usize, usize)>> = vec![None; body.locals.len()];
    let mut non_entry_undef_count = vec![0u32; body.locals.len()];
    let entry_has_pred = body.blocks.iter().any(|b| b.term.successors().contains(&0));
    for &p in &body.params {
        def_count[p as usize] = 2;
        non_entry_undef_count[p as usize] = 2;
    }
    for &l in &uninit {
        def_count[l as usize] = 2;
        non_entry_undef_count[l as usize] = 2;
    }
    for (bi, block) in body.blocks.iter().enumerate() {
        let is_pure_entry = bi == 0 && !entry_has_pred;
        for (si, stmt) in block.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind {
                def_count[*l as usize] = def_count[*l as usize].saturating_add(1);
                let is_entry_undef = is_pure_entry
                    && matches!(rv, RValue::Use(Operand::Const(Const::Undef)));
                if !is_entry_undef {
                    non_entry_undef_count[*l as usize] =
                        non_entry_undef_count[*l as usize].saturating_add(1);
                    non_entry_undef_def[*l as usize] = Some((bi, si));
                }
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&block.term) {
            def_count[l as usize] = def_count[l as usize].saturating_add(2);
            non_entry_undef_count[l as usize] =
                non_entry_undef_count[l as usize].saturating_add(2);
        }
    }
    let in_loop = crate::mir::blocks_on_a_cycle(body);
    let mut sum_defs: Vec<Option<SumDef>> = vec![None; body.locals.len()];
    for (bi, block) in body.blocks.iter().enumerate() {
        for (si, stmt) in block.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(l), RValue::SumNew { tag, slot, value, desc, .. }) = &stmt.kind
                && def_count[*l as usize] == 1
            {
                let src = match value {
                    Operand::Copy(Place::Local(s))
                        if non_entry_undef_count[*s as usize] == 1
                            && !body.locals[*s as usize].cell
                            && !body.locals[*s as usize].boxed
                            && let Some((sbi, ssi)) = non_entry_undef_def[*s as usize]
                            && ((sbi == bi && ssi < si) || !in_loop.contains(&(sbi as BlockId))) =>
                    {
                        Some(*s)
                    }
                    _ => None,
                };
                sum_defs[*l as usize] =
                    Some(SumDef { tag: *tag, slot: *slot, desc: desc.clone(), val: value.clone(), src });
            }
        }
    }
    loop {
        let mut grew = false;
        for block in &body.blocks {
            for stmt in &block.stmts {
                if let StmtKind::Assign(
                    Place::Local(l),
                    RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                    | RValue::Load(Place::Local(src)),
                ) = &stmt.kind
                    && def_count[*l as usize] == 1
                    && sum_defs[*l as usize].is_none()
                    && let Some(info) = sum_defs[*src as usize].clone()
                {
                    sum_defs[*l as usize] = Some(info);
                    grew = true;
                }
            }
        }
        if !grew { break; }
    }

    loop {
        let mut changed = false;
        for block in &body.blocks {
            for stmt in &block.stmts {
                if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind {
                    let value = evaluate_with_sums(rv, &facts, &sum_defs, strings).map_or_else(|f| f, Fact::Known);
                    changed |= facts[*l as usize].merge(value);
                }
            }
            if let Some(l) = crate::mir::terminator_writes(&block.term) {
                let value = match &block.term {
                    Term::Call { func: Callee::Runtime(name), args, .. } => {
                        runtime_with_sums(name, args, &facts, &sum_defs, strings)
                    }
                    _ => Err(Fact::Unknown),
                };
                changed |= facts[l as usize].merge(value.map_or_else(|f| f, Fact::Known));
            }
        }
        if !changed { break; }
    }
    let mut pruned = false;
    let locals = &body.locals;
    for block in &mut body.blocks {
        for stmt in &mut block.stmts {
            if let StmtKind::Assign(dest, rv) = &mut stmt.kind {
                if let Ok(value) = evaluate_with_sums(rv, &facts, &sum_defs, strings) {
                    let repr_ok = match (dest, &value) {
                        (Place::Local(l), Value::Int(_)) => locals[*l as usize].repr == crate::ty::Repr::Int,
                        (Place::Local(l), Value::Float(_)) => locals[*l as usize].repr == crate::ty::Repr::F64,
                        _ => true,
                    };
                    if repr_ok {
                        *rv = emit(value, strings, ptr_bytes);
                    }
                } else if let (
                    Place::Local(dst),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
                        slot,
                        ..
                    },
                ) = (dest, &*rv)
                    && let Some(def) = &sum_defs[*l as usize]
                    && def.slot == *slot
                    && let Some(src) = def.src
                    && locals[*dst as usize].ty == locals[src as usize].ty
                    && locals[*dst as usize].repr == locals[src as usize].repr
                {
                    *rv = RValue::Use(Operand::Copy(Place::Local(src)));
                }
            }
        }
        if let Term::Call { func: Callee::Runtime(name), args, dest, ret, .. } = &block.term
            && let Ok(value) = runtime_with_sums(name, args, &facts, &sum_defs, strings)
        {
            if let Some(dest) = dest {
                block.stmts.push(Stmt::new(StmtKind::Assign(dest.clone(), emit(value, strings, ptr_bytes)), block.span));
            }
            block.term = Term::Goto(*ret);
            pruned = true;
        }
        if let Term::If { cond, then, else_ } = &block.term
            && let Ok(Value::Bool(value)) = operand(cond, &facts, strings)
        {
            block.term = Term::Goto(if value { *then } else { *else_ });
            pruned = true;
        }
        if let Term::Switch { scrutinee, arms, default } = &block.term
            && let Ok(value) = operand(scrutinee, &facts, strings)
        {
            let matched = match &value {
                Value::Int(v) if arms.iter().all(|(c, _)| matches!(c, Const::Int(_))) => Some(
                    arms.iter()
                        .find_map(|(c, target)| matches!(c, Const::Int(n) if n == v).then_some(*target))
                        .unwrap_or(*default),
                ),
                Value::Float(v) if arms.iter().all(|(c, _)| matches!(c, Const::F64(_))) => {
                    let fv = f64::from_bits(*v);
                    Some(
                        arms.iter()
                            .find_map(|(c, target)| {
                                matches!(c, Const::F64(n) if f64::from_bits(*n) == fv).then_some(*target)
                            })
                            .unwrap_or(*default),
                    )
                }
                Value::Bool(v) if arms.iter().all(|(c, _)| matches!(c, Const::Bool(_))) => Some(
                    arms.iter()
                        .find_map(|(c, target)| matches!(c, Const::Bool(b) if b == v).then_some(*target))
                        .unwrap_or(*default),
                ),
                Value::Str(v) if arms.iter().all(|(c, _)| matches!(c, Const::Str(_))) => Some(
                    arms.iter()
                        .find_map(|(c, target)| match c {
                            Const::Str(id) if strings.get(*id as usize).is_some_and(|s| s == v) => Some(*target),
                            _ => None,
                        })
                        .unwrap_or(*default),
                ),
                _ => None,
            };
            if let Some(target) = matched {
                block.term = Term::Goto(target);
                pruned = true;
            }
        }
    }
    if pruned { crate::mir::clear_unreachable(body); }
    loop {
        let mut read = vec![false; facts.len()];
        for block in &body.blocks {
            for stmt in &block.stmts {
                for l in crate::mir::statement_effects(&stmt.kind).0 { read[l as usize] = true; }
            }
            for l in crate::mir::terminator_reads(&block.term) { read[l as usize] = true; }
        }
        let mut changed = false;
        let locals = &body.locals;
        for block in &mut body.blocks {
            block.stmts.retain(|stmt| {
                // An expression statement over the same rvalues does nothing
                // either, and it was the one read keeping a discarded call
                // answer's chain of copies alive into the counting pass. Not a
                // read of a frame group's member, which is there to keep the
                // whole group alive to the body's exit (`own::storage`).
                let holds_group = matches!(&stmt.kind, StmtKind::Eval(RValue::Use(Operand::Copy(Place::Local(l)))) if locals[*l as usize].group.is_some());
                let dead = matches!(
                    &stmt.kind,
                    StmtKind::Assign(Place::Local(l), rv)
                        if !read[*l as usize]
                            && locals[*l as usize].group.is_none()
                            && (discardable(rv) || evaluate_with_sums(rv, &facts, &sum_defs, strings).is_ok())
                ) || (!holds_group && matches!(&stmt.kind, StmtKind::Eval(rv) if discardable(rv)));
                changed |= dead;
                !dead
            });
        }
        if !changed { break; }
    }
}

#[cfg(test)]
mod sum_eq_tests {
    use super::*;
    use crate::ty::{Repr, SumSlot, Ty};

    fn sum_new_f64(dst: LocalId, tag: u8, val: Operand) -> Stmt {
        Stmt::new(
            StmtKind::Assign(
                Place::Local(dst),
                RValue::SumNew { tag, slot: SumSlot::Box, value: val, desc: None, on_stack: false },
            ),
            oxc_span::Span::default(),
        )
    }

    #[test]
    fn folds_ts_sum_eq_switch_and_prunes_dead_arms() {
        let mut body = Body::new("dual_fold".into(), (Ty::Void, Repr::Int));
        let b0 = body.new_block();
        let b_chk1 = body.new_block();
        let b_chk2 = body.new_block();
        let b_chk3 = body.new_block();
        let b_arm0 = body.new_block();
        let b_arm1 = body.new_block();
        let b_arm2 = body.new_block();
        let b_arm3 = body.new_block();
        let b_default = body.new_block();

        let num_tag: u8 = 1;
        // Pack kind NUM=2 at nibble for tag 1.
        let kinds = 2i64 << (4 * num_tag as i64);

        let n_two = body.new_temp(Ty::Num, Repr::F64);
        let arity = body.new_temp(Ty::Unknown, Repr::Int);
        let c0 = body.new_temp(Ty::Unknown, Repr::Int);
        let c1 = body.new_temp(Ty::Unknown, Repr::Int);
        let c2 = body.new_temp(Ty::Unknown, Repr::Int);
        let c3 = body.new_temp(Ty::Unknown, Repr::Int);
        let eq0 = body.new_temp(Ty::Bool, Repr::Int);
        let eq1 = body.new_temp(Ty::Bool, Repr::Int);
        let eq2 = body.new_temp(Ty::Bool, Repr::Int);
        let eq3 = body.new_temp(Ty::Bool, Repr::Int);

        // arity = SumNew(Cast(IntToF64, 2)) to verify Fact::Known propagation through SumNew.
        body.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(n_two),
                RValue::Cast { op: CastOp::IntToF64, val: Operand::Const(Const::Int(2)) },
            ),
            oxc_span::Span::default(),
        ));
        body.blocks[b0 as usize]
            .stmts
            .push(sum_new_f64(arity, num_tag, Operand::Copy(Place::Local(n_two))));

        let mk_eq = |dst: LocalId, rhs: LocalId| {
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Call {
                        func: Callee::Runtime("ts_sum_eq"),
                        args: vec![
                            Operand::Copy(Place::Local(arity)),
                            Operand::Copy(Place::Local(rhs)),
                            Operand::Const(Const::Int(kinds)),
                            Operand::Const(Const::Int(kinds)),
                            Operand::Const(Const::Int(0)),
                        ],
                    },
                ),
                oxc_span::Span::default(),
            )
        };

        body.blocks[b0 as usize]
            .stmts
            .push(sum_new_f64(c0, num_tag, Operand::Const(Const::F64(0.0_f64.to_bits()))));
        body.blocks[b0 as usize].stmts.push(mk_eq(eq0, c0));
        body.blocks[b0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(eq0)), then: b_arm0, else_: b_chk1 };

        body.blocks[b_chk1 as usize]
            .stmts
            .push(sum_new_f64(c1, num_tag, Operand::Const(Const::F64(1.0_f64.to_bits()))));
        body.blocks[b_chk1 as usize].stmts.push(mk_eq(eq1, c1));
        body.blocks[b_chk1 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(eq1)), then: b_arm1, else_: b_chk2 };

        body.blocks[b_chk2 as usize]
            .stmts
            .push(sum_new_f64(c2, num_tag, Operand::Const(Const::F64(2.0_f64.to_bits()))));
        body.blocks[b_chk2 as usize].stmts.push(mk_eq(eq2, c2));
        body.blocks[b_chk2 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(eq2)), then: b_arm2, else_: b_chk3 };

        body.blocks[b_chk3 as usize]
            .stmts
            .push(sum_new_f64(c3, num_tag, Operand::Const(Const::F64(3.0_f64.to_bits()))));
        body.blocks[b_chk3 as usize].stmts.push(mk_eq(eq3, c3));
        body.blocks[b_chk3 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(eq3)), then: b_arm3, else_: b_default };

        for (blk, name) in [
            (b_arm0, "arm0"),
            (b_arm1, "arm1"),
            (b_arm2, "arm2"),
            (b_arm3, "arm3"),
            (b_default, "default"),
        ] {
            body.blocks[blk as usize].stmts.push(Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Static(name.into()),
                    args: Vec::new(),
                }),
                oxc_span::Span::default(),
            ));
            body.blocks[blk as usize].term = Term::Return(None);
        }

        run(&mut body, &mut Vec::new(), 8);

        // No runtime `ts_sum_eq` calls remain anywhere in the body.
        for blk in &body.blocks {
            for st in &blk.stmts {
                assert!(
                    !matches!(
                        &st.kind,
                        StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_sum_eq"), .. })
                    ),
                    "ts_sum_eq should have been folded away"
                );
            }
        }
        // Only arm2 remains live; arm0, arm1, arm3, and default are pruned.
        assert_eq!(body.blocks[b_arm2 as usize].stmts.len(), 1);
        for dead in [b_arm0, b_arm1, b_arm3, b_default] {
            assert!(body.blocks[dead as usize].stmts.is_empty());
            assert!(matches!(body.blocks[dead as usize].term, Term::Unreachable));
        }
    }

    #[test]
    fn eval_const_sum_eq_respects_js_semantics() {
        let num_kinds = 2i64 << 4; // tag 1 => NUM(2)
        let str_kinds = 1i64 << 8; // tag 2 => STR(1)
        let nan = (1u8, SumSlot::Box, SumConst::F64(f64::NAN.to_bits()));
        let pos0 = (1u8, SumSlot::Box, SumConst::F64(0.0_f64.to_bits()));
        let neg0 = (1u8, SumSlot::Box, SumConst::F64((-0.0_f64).to_bits()));
        let num2 = (1u8, SumSlot::Box, SumConst::F64(2.0_f64.to_bits()));
        let str2 = (2u8, SumSlot::Ptr, SumConst::Str("2"));

        // NaN !== NaN under === (mode 0), true under SameValueZero (1) and SameValue (2).
        assert_eq!(eval_const_sum_eq(nan, nan, num_kinds, num_kinds, 0), Some(false));
        assert_eq!(eval_const_sum_eq(nan, nan, num_kinds, num_kinds, 1), Some(true));
        assert_eq!(eval_const_sum_eq(nan, nan, num_kinds, num_kinds, 2), Some(true));

        // -0 === +0 under === (0) and SameValueZero (1), false under SameValue (2).
        assert_eq!(eval_const_sum_eq(neg0, pos0, num_kinds, num_kinds, 0), Some(true));
        assert_eq!(eval_const_sum_eq(neg0, pos0, num_kinds, num_kinds, 1), Some(true));
        assert_eq!(eval_const_sum_eq(neg0, pos0, num_kinds, num_kinds, 2), Some(false));

        // String vs number are never equal.
        assert_eq!(eval_const_sum_eq(num2, str2, num_kinds, str_kinds, 0), Some(false));
    }

    #[test]
    fn does_not_fold_ts_sum_eq_with_unknown_operand() {
        let mut body = Body::new("unknown_sum".into(), (Ty::Bool, Repr::Int));
        let b0 = body.new_block();
        let param = body.new_local(Ty::Num, Repr::F64, Some("p".into()));
        body.params.push(param);
        let a = body.new_temp(Ty::Unknown, Repr::Int);
        let b = body.new_temp(Ty::Unknown, Repr::Int);
        let eq = body.new_temp(Ty::Bool, Repr::Int);
        let kinds = 2i64 << 4;

        body.blocks[b0 as usize]
            .stmts
            .push(sum_new_f64(a, 1, Operand::Copy(Place::Local(param))));
        body.blocks[b0 as usize]
            .stmts
            .push(sum_new_f64(b, 1, Operand::Const(Const::F64(2.0_f64.to_bits()))));
        body.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(eq),
                RValue::Call {
                    func: Callee::Runtime("ts_sum_eq"),
                    args: vec![
                        Operand::Copy(Place::Local(a)),
                        Operand::Copy(Place::Local(b)),
                        Operand::Const(Const::Int(kinds)),
                        Operand::Const(Const::Int(kinds)),
                        Operand::Const(Const::Int(0)),
                    ],
                },
            ),
            oxc_span::Span::default(),
        ));
        body.blocks[b0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(eq))));

        run(&mut body, &mut Vec::new(), 8);

        assert!(body.blocks[b0 as usize].stmts.iter().any(|st| matches!(
            &st.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_sum_eq"), .. })
        )));
    }
}

// ---------------------------------------------------------------------------
// Whole-program pure dominating read CSE & safe static closure promotion
// ---------------------------------------------------------------------------

fn sum_slot_key(slot: crate::ty::SumSlot) -> u8 {
    match slot {
        crate::ty::SumSlot::Ptr => 0,
        crate::ty::SumSlot::Bool => 1,
        crate::ty::SumSlot::Null => 2,
        crate::ty::SumSlot::Box => 3,
        crate::ty::SumSlot::Desc => 4,
    }
}

fn is_map_prop_get_rt(name: &str) -> bool {
    matches!(
        name,
        "ts_unknown_member"
            | "ts_map_property_get"
            | "ts_map_get_str_unknown"
            | "ts_map_get_str_unknown_own"
    )
}

fn is_fn_prop_get_rt(name: &str) -> bool {
    name == "ts_function_property_get"
}

/// An ES6 `Map` (`Ty::Map`) never carries a shape-view (`TS_MAP_VF_VIEW`),
/// dynamic prototype, or `property_get` hook, so `ts_map_get_str_unknown_own`
/// on a `Ty::Map` local is unconditionally `no_write` and `cse_pure`.
fn is_typed_map_own_get(func: &Callee, args: &[Operand], locals: &[LocalDecl]) -> bool {
    matches!(func, Callee::Runtime("ts_map_get_str_unknown_own"))
        && args.len() == 2
        && matches!(
            &args[0],
            Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))
                if matches!(locals[*m as usize].ty.inner(), Ty::Map(..))
        )
}

/// Pure LLVM-emitted helpers invoked via `Callee::Static` that have no MIR `Body`.
fn is_emit_only_pure_static(bare: &str) -> bool {
    matches!(
        bare,
        "ts.str.index.i" | "ts.str.index" | "ts.str.char_code_at.i" | "ts.str.char_code_at"
    )
}

/// Bodies that can back a `PropertyAccess::Read` witness slot (`view_property_get`).
fn is_vt_prop_read_body(body: &Body) -> bool {
    let bare = body.name.trim_start_matches('@');
    bare.starts_with("vt.pread.")
        || bare == "vt.prop.opaque"
        || ((bare.starts_with("vt.absent.prop.") || bare.starts_with("vt.prop.refuse."))
            && body.ret.0 == Ty::Unknown)
}

/// Exact compile-time mirror of `ts_index_key` in `runtime/collections.c`.
fn eval_index_key(prop: &str) -> i64 {
    let bytes = prop.as_bytes();
    if bytes.is_empty() || bytes.len() > 15 {
        return -1;
    }
    if bytes[0] == b'0' && bytes.len() > 1 {
        return -1;
    }
    let mut index: i64 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return -1;
        }
        index = index * 10 + i64::from(b - b'0');
    }
    index
}

/// Tracks an immediately preceding `ts_require_property_receiver(w)` call so a
/// following `Callee::Bound` emitted by `Builder::view_property_get` can be
/// distinguished from arbitrary interface method calls (`Callee::Bound`).
#[derive(Clone, Copy, PartialEq, Eq)]
struct ReqRecvState {
    witness: LocalId,
    req_span: oxc_span::Span,
    unbox_span: Option<oxc_span::Span>,
}

fn req_recv_arg(func: &Callee, args: &[Operand]) -> Option<LocalId> {
    if !matches!(func, Callee::Runtime("ts_require_property_receiver")) || args.len() != 1 {
        return None;
    }
    match &args[0] {
        Operand::Copy(Place::Local(w)) => Some(*w),
        _ => None,
    }
}

fn is_view_unbox_callee(func: &Callee) -> bool {
    matches!(func, Callee::Static(name) if name.trim_start_matches('@').starts_with("ts.unbox.view."))
}

fn is_view_prop_read_bound(
    func: &Callee,
    args: &[Operand],
    dest_local: Option<LocalId>,
    call_span: oxc_span::Span,
    req: Option<ReqRecvState>,
    locals: &[LocalDecl],
) -> bool {
    let Some(req) = req else {
        return false;
    };
    let Some(dst) = dest_local else {
        return false;
    };
    if locals[dst as usize].ty != Ty::Unknown {
        return false;
    }
    let Callee::Bound { witness, .. } = func else {
        return false;
    };
    let (Operand::Copy(Place::Local(w)) | Operand::Move(Place::Local(w))) = witness else {
        return false;
    };
    if *w != req.witness || !matches!(args, [Operand::Const(Const::Int(0))]) {
        return false;
    }
    if call_span == oxc_span::Span::default() {
        req.req_span == call_span
    } else {
        req.req_span == call_span || req.unbox_span == Some(call_span)
    }
}

fn advance_req_recv_view_of(
    req: Option<ReqRecvState>,
    dst: LocalId,
    rv: &RValue,
    span: oxc_span::Span,
) -> Option<ReqRecvState> {
    let mut r = req?;
    let RValue::ViewOf { value, .. } = rv else {
        return None;
    };
    let (Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))) = value else {
        return None;
    };
    if *src != r.witness {
        return None;
    }
    let span_ok = if span == oxc_span::Span::default() {
        r.req_span == span
    } else {
        r.req_span == span || r.unbox_span == Some(span)
    };
    if !span_ok {
        return None;
    }
    r.witness = dst;
    Some(r)
}

/// Runtime helpers that neither mutate JS-visible state nor allocate a fresh JS
/// object with distinct `===` pointer identity on repeated calls.
fn rt_is_cse_pure_direct(name: &str) -> bool {
    if crate::rt::find(name)
        .is_some_and(|r| r.flags.has(crate::rt::Flag::PURE) && !r.flags.has(crate::rt::Flag::LOOP))
    {
        return true;
    }
    matches!(
        name,
        "ts_obj_dup"
            | "ts_obj_drop"
            | "ts_str_dup"
            | "ts_str_drop"
            | "ts_array_dup"
            | "ts_array_drop"
            | "ts_map_dup"
            | "ts_map_drop"
            | "ts_iface_drop"
            | "ts_closure_drop"
            | "ts_box_drop"
            | "ts_unknown_dup"
            | "ts_unknown_drop"
            | "ts_str_eq"
            | "ts_str_loose_eq"
            | "ts_str_cmp"
            | "ts_str_u16_len"
            | "ts_str_index"
            | "ts_sum_eq"
            | "ts_sum_eq_str"
            | "ts_sum_eq_num"
            | "ts_iface_value"
            | "ts_iface_identity"
            | "ts_iface_is_wrapped"
            | "ts_iface_unwrap"
            | "ts_unknown_identity"
            | "ts_closure_identity"
            | "ts_is_js_object"
            | "ts_val_has_iterator"
            | "ts_class_is"
            | "ts_class_base"
            | "ts_num_of_word"
            | "ts_index_key"
            | "ts_array_unknown_at"
            | "ts_object_prototype"
            | "ts_builtin_prototype"
            | "ts_require_property_receiver"
            | "ts_null_assert"
            | "ts_null_read"
            | "ts_type_error"
            | "ts_range_error"
            | "ts_unknown_cast"
            | "ts_unknown_opaque"
            | "ts_unknown_array"
            | "ts_unknown_record"
            | "ts_view_missing"
            | "ts_layout_key_absent"
            | "ts_not_a_function"
            | "ts_fn_missing_arg"
            | "ts_oob"
            | "ts_map_has_str"
            | "ts_map_size"
            | "ts_map_is_empty"
            | "ts_map_slot"
            | "ts_map_slot_int"
            | "ts_map_slot_f64"
            | "ts_map_slot_str"
            | "ts_map_slot_sum_int"
            | "ts_map_slot_sum_f64"
            | "ts_map_slot_sum_str"
            | "ts_map_slot_any_int"
            | "ts_map_slot_any_f64"
            | "ts_map_slot_any_str"
            | "ts_map_slot_read_number"
            | "ts_map_slot_holds_string"
            | "ts_map_slot_read_string"
            | "ts_map_slot_unknown"
            | "ts_map_missed_str"
            | "ts_map_set_query"
            | "ts_map_set_property_get"
            | "ts_map_inline_get"
            | "ts_map_view_source"
            | "ts_map_is_null_proto"
            | "ts_map_get_proto"
            | "ts_dict_has_sym"
            | "ts_fn_has_properties"
            | "ts_fn_name"
            | "ts_fn_length"
            | "ts_error_get_prop"
            | "ts_bigint_cmp"
            | "ts_bigint_word"
            | "ts_bigint_to_i64_wrap"
    )
}

/// Runtime helpers that do not mutate any existing JS-visible object/global
/// state (they may allocate fresh objects/strings or throw without mutating).
fn rt_is_no_write_direct(name: &str) -> bool {
    if rt_is_cse_pure_direct(name) {
        return true;
    }
    if crate::rt::find(name).is_some_and(|r| {
        r.flags.has(crate::rt::Flag::READONLY)
            && !r.flags.has(crate::rt::Flag::LOOP)
            && !name.starts_with("ts_map_set_")
    }) {
        return true;
    }
    matches!(
        name,
        "ts_map_proto_has"
            | "ts_function_property_has"
            | "ts_function_property_query"
            | "ts_alloc"
            | "ts_alloc_raw"
            | "ts_free"
            | "ts_str_new"
            | "ts_str_new_lit"
            | "ts_str_concat"
            | "ts_str_concat_n"
            | "ts_str_slice"
            | "ts_str_substring"
            | "ts_str_upper"
            | "ts_str_lower"
            | "ts_str_trim"
            | "ts_str_index_of"
            | "ts_str_starts_with"
            | "ts_str_ends_with"
            | "ts_str_includes"
            | "ts_str_char_code_at"
            | "ts_str_char_at"
            | "ts_str_to_num"
            | "ts_f64_wrap_i64"
            | "ts_iface_new"
            | "ts_closure_new"
    )
}

/// Non-call rvalue classification: `(no_write, cse_pure)`.
/// `no_write` means the rvalue mutates no existing heap/global/cell state.
/// `cse_pure` additionally forbids allocating a fresh JS object/closure with
/// observable `===` pointer identity.
fn rv_non_call_purity(rv: &RValue) -> (bool, bool) {
    match rv {
        RValue::Use(_)
        | RValue::Binary(..)
        | RValue::Integer { .. }
        | RValue::Unary(..)
        | RValue::Cast { .. }
        | RValue::Load(_)
        | RValue::Len(_)
        | RValue::Box(..)
        | RValue::Unbox(..)
        | RValue::ToBits(_)
        | RValue::FromBits(..)
        | RValue::IsInstance { .. }
        | RValue::IsExactClass { .. }
        | RValue::UnionTag { .. }
        | RValue::UnionIndex(_)
        | RValue::SumNew { .. }
        | RValue::SumTag(_)
        | RValue::DescIs { .. }
        | RValue::DescWord(_)
        | RValue::DescId(_)
        | RValue::IfaceNew { .. }
        | RValue::ViewOf { .. }
        | RValue::Recast { .. }
        | RValue::IfaceIdentity(_)
        | RValue::SumGet { .. }
        | RValue::SumRetag { .. }
        | RValue::ConcatN(_)
        | RValue::Closure { kind: ClosureKind::Static | ClosureKind::Adapter, .. } => (true, true),
        RValue::Array { .. }
        | RValue::Object { .. }
        | RValue::Tuple { .. }
        | RValue::NewCell(_)
        | RValue::Closure { kind: ClosureKind::Fresh, .. } => (true, false),
        RValue::New { .. }
        | RValue::NativeNew { .. }
        | RValue::Closure { kind: ClosureKind::Class | ClosureKind::Founder, .. }
        | RValue::Member { .. }
        | RValue::FfiPool(_)
        | RValue::NapiFrom(_)
        | RValue::NapiInto(_)
        | RValue::NapiCall(_)
        | RValue::NapiNew(_)
        | RValue::NapiExports(_)
        | RValue::AppendN(_)
        | RValue::Call { .. } => (false, false),
    }
}

struct DynPropRegistry {
    map_callbacks: Vec<usize>,
    map_opaque: bool,
    fn_callbacks: Vec<usize>,
    fn_calls_map: bool,
    fn_opaque: bool,
}

fn collect_dyn_prop_registry(bodies: &[Body], name_to_idx: &HashMap<&str, usize>) -> DynPropRegistry {
    let mut reg = DynPropRegistry {
        map_callbacks: Vec::new(),
        map_opaque: false,
        fn_callbacks: Vec::new(),
        fn_calls_map: false,
        fn_opaque: false,
    };
    let mut map_seen: HashSet<usize> = HashSet::default();
    let mut fn_seen: HashSet<usize> = HashSet::default();
    let mut uses_shape_view_ops = false;

    let mut resolve_cb = |op: &Operand,
                          local_consts: &HashMap<LocalId, Const>,
                          is_fn_proto: bool,
                          reg: &mut DynPropRegistry| {
        let c = match op {
            Operand::Const(c) => Some(c),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => local_consts.get(l),
            _ => None,
        };
        match c {
            Some(Const::Null | Const::Undef | Const::Int(0)) => {}
            Some(Const::Global("ts_function_property_get")) if is_fn_proto => {}
            Some(Const::Global("ts_map_property_get")) if is_fn_proto => {
                reg.fn_calls_map = true;
            }
            Some(Const::FnRef(name)) => {
                let bare = name.trim_start_matches('@');
                if let Some(&idx) = name_to_idx.get(bare) {
                    if is_fn_proto {
                        if fn_seen.insert(idx) {
                            reg.fn_callbacks.push(idx);
                        }
                    } else if map_seen.insert(idx) {
                        reg.map_callbacks.push(idx);
                    }
                } else if is_fn_proto {
                    reg.fn_opaque = true;
                } else {
                    reg.map_opaque = true;
                }
            }
            _ => {
                if is_fn_proto {
                    reg.fn_opaque = true;
                } else {
                    reg.map_opaque = true;
                }
            }
        }
    };

    for body in bodies {
        for blk in &body.blocks {
            let mut local_consts: HashMap<LocalId, Const> = HashMap::default();
            for stmt in &blk.stmts {
                match &stmt.kind {
                    StmtKind::Assign(Place::Local(l), rv) => {
                        crate::mir::rvalue_reads(rv, &mut |o| {
                            if matches!(o, Operand::Const(Const::Global("ts.shape_view_ops"))) {
                                uses_shape_view_ops = true;
                            }
                        });
                        if let RValue::Call { func: Callee::Runtime(rt), args } = rv {
                            match *rt {
                                "ts_map_set_property_get" | "ts_map_new_proto" => {
                                    if let Some(cb) = args.get(1) {
                                        resolve_cb(cb, &local_consts, false, &mut reg);
                                    } else {
                                        reg.map_opaque = true;
                                    }
                                }
                                "ts_map_set_proto" => {
                                    if let Some(cb) = args.get(2) {
                                        resolve_cb(cb, &local_consts, false, &mut reg);
                                    } else {
                                        reg.map_opaque = true;
                                    }
                                }
                                "ts_map_new_view" => {
                                    uses_shape_view_ops = true;
                                }
                                "ts_function_property_set_prototype" => {
                                    if let Some(cb) = args.get(3) {
                                        resolve_cb(cb, &local_consts, true, &mut reg);
                                    } else {
                                        reg.fn_opaque = true;
                                    }
                                }
                                _ => {}
                            }
                        }
                        if let RValue::Use(Operand::Const(c)) = rv {
                            local_consts.insert(*l, c.clone());
                        } else if let RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                            | RValue::Load(Place::Local(src)) = rv
                            && let Some(c) = local_consts.get(src).cloned()
                        {
                            local_consts.insert(*l, c);
                        } else {
                            local_consts.remove(l);
                        }
                    }
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => {
                        crate::mir::rvalue_reads(rv, &mut |o| {
                            if matches!(o, Operand::Const(Const::Global("ts.shape_view_ops"))) {
                                uses_shape_view_ops = true;
                            }
                        });
                        if let RValue::Call { func: Callee::Runtime(rt), args } = rv {
                            match *rt {
                                "ts_map_set_property_get" | "ts_map_new_proto" => {
                                    if let Some(cb) = args.get(1) {
                                        resolve_cb(cb, &local_consts, false, &mut reg);
                                    } else {
                                        reg.map_opaque = true;
                                    }
                                }
                                "ts_map_set_proto" => {
                                    if let Some(cb) = args.get(2) {
                                        resolve_cb(cb, &local_consts, false, &mut reg);
                                    } else {
                                        reg.map_opaque = true;
                                    }
                                }
                                "ts_map_new_view" => {
                                    uses_shape_view_ops = true;
                                }
                                "ts_function_property_set_prototype" => {
                                    if let Some(cb) = args.get(3) {
                                        resolve_cb(cb, &local_consts, true, &mut reg);
                                    } else {
                                        reg.fn_opaque = true;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Term::Call { func: Callee::Runtime(rt), args, .. } = &blk.term {
                for a in args {
                    if matches!(a, Operand::Const(Const::Global("ts.shape_view_ops"))) {
                        uses_shape_view_ops = true;
                    }
                }
                match *rt {
                    "ts_map_set_property_get" | "ts_map_new_proto" => {
                        if let Some(cb) = args.get(1) {
                            resolve_cb(cb, &local_consts, false, &mut reg);
                        } else {
                            reg.map_opaque = true;
                        }
                    }
                    "ts_map_set_proto" => {
                        if let Some(cb) = args.get(2) {
                            resolve_cb(cb, &local_consts, false, &mut reg);
                        } else {
                            reg.map_opaque = true;
                        }
                    }
                    "ts_map_new_view" => {
                        uses_shape_view_ops = true;
                    }
                    "ts_function_property_set_prototype" => {
                        if let Some(cb) = args.get(3) {
                            resolve_cb(cb, &local_consts, true, &mut reg);
                        } else {
                            reg.fn_opaque = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    if uses_shape_view_ops {
        if let Some(&idx) = name_to_idx.get("ts.view_ops.get_str") {
            if map_seen.insert(idx) {
                reg.map_callbacks.push(idx);
            }
        } else {
            reg.map_opaque = true;
        }
    }

    reg
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyVal {
    TargetStr,
    OtherStr(u32),
    Int(i64),
    Bool(bool),
}

fn eval_key_operand(op: &Operand, vals: &HashMap<LocalId, KeyVal>, key_local: LocalId, prop: &str, strings: &[String]) -> Option<KeyVal> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if *l == key_local {
                Some(KeyVal::TargetStr)
            } else {
                vals.get(l).copied()
            }
        }
        Operand::Const(Const::Str(sid)) => {
            if strings.get(*sid as usize).is_some_and(|s| s == prop) {
                Some(KeyVal::TargetStr)
            } else {
                Some(KeyVal::OtherStr(*sid))
            }
        }
        Operand::Const(Const::Int(n)) => Some(KeyVal::Int(*n)),
        Operand::Const(Const::Bool(b)) => Some(KeyVal::Bool(*b)),
        _ => None,
    }
}

struct KeyPureCtx<'a> {
    bodies: &'a [Body],
    name_to_idx: &'a HashMap<&'a str, usize>,
    strings: &'a [String],
    reg: &'a DynPropRegistry,
    no_write_vec: &'a [bool],
    cse_pure_vec: &'a [bool],
    prop_get_bodies: &'a [usize],
}

/// Checks whether invoking `start_bodies` with `params[1] == prop` is guaranteed
/// to execute only non-mutating (`no_write`) operations, and whether all reached
/// operations are also `cse_pure` (no fresh JS object identity allocations).
fn check_key_pure(ctx: &KeyPureCtx<'_>, start_bodies: &[usize], prop: &str) -> (bool, bool) {
    let KeyPureCtx {
        bodies,
        name_to_idx,
        strings,
        reg,
        no_write_vec,
        cse_pure_vec,
        prop_get_bodies,
    } = *ctx;
    let mut visited_bodies: HashSet<usize> = HashSet::default();
    let mut body_queue: Vec<usize> = Vec::new();
    for &b in start_bodies {
        if visited_bodies.insert(b) {
            body_queue.push(b);
        }
    }
    let prop_u16_len = prop.encode_utf16().count() as i64;
    let prop_index_key = eval_index_key(prop);
    let mut all_cse_pure = true;

    while let Some(bi) = body_queue.pop() {
        if visited_bodies.len() > 16_384 {
            return (false, false);
        }
        let body = &bodies[bi];
        if body.is_async || body.is_generator || body.coroutine.is_some() || body.params.len() < 2 {
            return (false, false);
        }
        let key_local = body.params[1];
        if body.locals[key_local as usize].boxed || body.locals[key_local as usize].cell {
            return (false, false);
        }
        // Reject if `params[1]` is ever reassigned inside `body`.
        let key_written = body.blocks.iter().any(|blk| {
            blk.stmts.iter().any(|st| matches!(&st.kind, StmtKind::Assign(Place::Local(l), _) if *l == key_local))
                || crate::mir::terminator_writes(&blk.term) == Some(key_local)
        });
        if key_written {
            return (false, false);
        }

        let bare_body = body.name.trim_start_matches('@');
        let allows_index_bound = bare_body == "ts.map.proto_get"
            || bare_body.starts_with("ts.property.get.")
            || bare_body == "ts.view_ops.get_str"
            || bare_body.starts_with("ts.described.get.");

        let mut bb_vals: Vec<Option<HashMap<LocalId, KeyVal>>> = vec![None; body.blocks.len()];
        let mut bb_queue: Vec<BlockId> = Vec::new();
        if !body.blocks.is_empty() {
            let mut init: HashMap<LocalId, KeyVal> = HashMap::default();
            init.insert(key_local, KeyVal::TargetStr);
            bb_vals[ENTRY as usize] = Some(init);
            bb_queue.push(ENTRY);
        }

        while let Some(bid) = bb_queue.pop() {
            let blk = &body.blocks[bid as usize];
            let Some(mut vals) = bb_vals[bid as usize].clone() else {
                continue;
            };
            vals.insert(key_local, KeyVal::TargetStr);

            let check_call = |func: &Callee,
                                  args: &[Operand],
                                  vals: &HashMap<LocalId, KeyVal>,
                                  visited_bodies: &mut HashSet<usize>,
                                  body_queue: &mut Vec<usize>,
                                  all_cse_pure: &mut bool|
             -> bool {
                match func {
                    Callee::Intrinsic(..) => true,
                    Callee::Native(sig) => {
                        let nw = sig.flags.has(crate::ty::NativeFlags::PURE)
                            || sig.flags.has(crate::ty::NativeFlags::READONLY);
                        if !sig.flags.has(crate::ty::NativeFlags::PURE) {
                            *all_cse_pure = false;
                        }
                        nw
                    }
                    Callee::Static(name) | Callee::Lambda { func: name, .. } => {
                        let bare = name.trim_start_matches('@');
                        if is_emit_only_pure_static(bare) {
                            return true;
                        }
                        let Some(&ci) = name_to_idx.get(bare) else {
                            return false;
                        };
                        if no_write_vec[ci] && cse_pure_vec[ci] {
                            true
                        } else if args.len() >= 2
                            && eval_key_operand(&args[1], vals, key_local, prop, strings)
                                == Some(KeyVal::TargetStr)
                        {
                            if visited_bodies.insert(ci) {
                                body_queue.push(ci);
                            }
                            true
                        } else if no_write_vec[ci] {
                            *all_cse_pure = false;
                            true
                        } else {
                            false
                        }
                    }
                    Callee::Runtime(_) if is_typed_map_own_get(func, args, &body.locals) => true,
                    Callee::Runtime(rt) if is_map_prop_get_rt(rt) => {
                        if args.len() >= 2
                            && eval_key_operand(&args[1], vals, key_local, prop, strings)
                                == Some(KeyVal::TargetStr)
                            && !reg.map_opaque
                        {
                            for &cb in &reg.map_callbacks {
                                if visited_bodies.insert(cb) {
                                    body_queue.push(cb);
                                }
                            }
                            true
                        } else {
                            false
                        }
                    }
                    Callee::Runtime(rt) if is_fn_prop_get_rt(rt) => {
                        if args.len() >= 2
                            && eval_key_operand(&args[1], vals, key_local, prop, strings)
                                == Some(KeyVal::TargetStr)
                            && !reg.fn_opaque
                            && (!reg.fn_calls_map || !reg.map_opaque)
                        {
                            for &cb in &reg.fn_callbacks {
                                if visited_bodies.insert(cb) {
                                    body_queue.push(cb);
                                }
                            }
                            if reg.fn_calls_map {
                                for &cb in &reg.map_callbacks {
                                    if visited_bodies.insert(cb) {
                                        body_queue.push(cb);
                                    }
                                }
                            }
                            true
                        } else {
                            false
                        }
                    }
                    Callee::Runtime(rt) => {
                        if !rt_is_no_write_direct(rt) {
                            return false;
                        }
                        if !rt_is_cse_pure_direct(rt) {
                            *all_cse_pure = false;
                        }
                        true
                    }
                    // `view_index_get` inside `ts.map.proto_get` / `ts.property.get.*` /
                    // `ts.view_ops.get_str` dispatches exclusively to shared
                    // `ts.property.get.*` adapters (plus pure absent/refusal stubs).
                    Callee::Bound { .. }
                        if allows_index_bound
                            && args.len() == 2
                            && eval_key_operand(&args[0], vals, key_local, prop, strings)
                                == Some(KeyVal::TargetStr)
                            && matches!(args[1], Operand::Const(Const::Int(1))) =>
                    {
                        for &pg in prop_get_bodies {
                            if visited_bodies.insert(pg) {
                                body_queue.push(pg);
                            }
                        }
                        true
                    }
                    Callee::Closure(_)
                    | Callee::Virtual { .. }
                    | Callee::Bound { .. }
                    | Callee::Foreign { .. } => false,
                }
            };

            for stmt in &blk.stmts {
                match &stmt.kind {
                    StmtKind::StorageLive(_) | StmtKind::StorageDead(_) | StmtKind::Dup(_) | StmtKind::Drop(_) => {}
                    StmtKind::Eval(rv) => {
                        if let RValue::Call { func, args } = rv {
                            if !check_call(func, args, &vals, &mut visited_bodies, &mut body_queue, &mut all_cse_pure) {
                                return (false, false);
                            }
                        } else {
                            let (nw, cp) = rv_non_call_purity(rv);
                            if !nw {
                                return (false, false);
                            }
                            all_cse_pure &= cp;
                        }
                    }
                    StmtKind::Assign(Place::Local(dst), rv) => {
                        let new_val = match rv {
                            RValue::Use(o) => eval_key_operand(o, &vals, key_local, prop, strings),
                            RValue::Load(Place::Local(l)) => {
                                eval_key_operand(&Operand::Copy(Place::Local(*l)), &vals, key_local, prop, strings)
                            }
                            RValue::Unary(UnOp::Not, o) => match eval_key_operand(o, &vals, key_local, prop, strings) {
                                Some(KeyVal::Bool(b)) => Some(KeyVal::Bool(!b)),
                                _ => None,
                            },
                            RValue::Binary(op @ (BinOp::Eq | BinOp::Ne), a, b) => {
                                match (
                                    eval_key_operand(a, &vals, key_local, prop, strings),
                                    eval_key_operand(b, &vals, key_local, prop, strings),
                                ) {
                                    (Some(KeyVal::TargetStr), Some(KeyVal::TargetStr)) => {
                                        Some(KeyVal::Bool(*op == BinOp::Eq))
                                    }
                                    (Some(KeyVal::TargetStr), Some(KeyVal::OtherStr(_)))
                                    | (Some(KeyVal::OtherStr(_)), Some(KeyVal::TargetStr)) => {
                                        Some(KeyVal::Bool(*op == BinOp::Ne))
                                    }
                                    (Some(KeyVal::Int(x)), Some(KeyVal::Int(y))) => {
                                        Some(KeyVal::Bool(if *op == BinOp::Eq { x == y } else { x != y }))
                                    }
                                    (Some(KeyVal::Bool(x)), Some(KeyVal::Bool(y))) => {
                                        Some(KeyVal::Bool(if *op == BinOp::Eq { x == y } else { x != y }))
                                    }
                                    _ => None,
                                }
                            }
                            RValue::Binary(op @ (BinOp::Ge | BinOp::Gt | BinOp::Le | BinOp::Lt), a, b) => {
                                match (
                                    eval_key_operand(a, &vals, key_local, prop, strings),
                                    eval_key_operand(b, &vals, key_local, prop, strings),
                                ) {
                                    (Some(KeyVal::Int(x)), Some(KeyVal::Int(y))) => Some(KeyVal::Bool(match op {
                                        BinOp::Ge => x >= y,
                                        BinOp::Gt => x > y,
                                        BinOp::Le => x <= y,
                                        BinOp::Lt => x < y,
                                        _ => unreachable!(),
                                    })),
                                    _ => None,
                                }
                            }
                            RValue::Binary(BinOp::BitAnd, a, b) if body.locals[*dst as usize].ty == Ty::Bool => {
                                match (
                                    eval_key_operand(a, &vals, key_local, prop, strings),
                                    eval_key_operand(b, &vals, key_local, prop, strings),
                                ) {
                                    (Some(KeyVal::Bool(false)), _) | (_, Some(KeyVal::Bool(false))) => {
                                        Some(KeyVal::Bool(false))
                                    }
                                    (Some(KeyVal::Bool(true)), Some(KeyVal::Bool(true))) => {
                                        Some(KeyVal::Bool(true))
                                    }
                                    _ => None,
                                }
                            }
                            RValue::Binary(BinOp::BitOr, a, b) if body.locals[*dst as usize].ty == Ty::Bool => {
                                match (
                                    eval_key_operand(a, &vals, key_local, prop, strings),
                                    eval_key_operand(b, &vals, key_local, prop, strings),
                                ) {
                                    (Some(KeyVal::Bool(true)), _) | (_, Some(KeyVal::Bool(true))) => {
                                        Some(KeyVal::Bool(true))
                                    }
                                    (Some(KeyVal::Bool(false)), Some(KeyVal::Bool(false))) => {
                                        Some(KeyVal::Bool(false))
                                    }
                                    _ => None,
                                }
                            }
                            RValue::Call { func: Callee::Runtime("ts_str_u16_len"), args }
                                if args.len() == 1
                                    && eval_key_operand(&args[0], &vals, key_local, prop, strings)
                                        == Some(KeyVal::TargetStr) =>
                            {
                                Some(KeyVal::Int(prop_u16_len))
                            }
                            RValue::Call { func: Callee::Runtime("ts_index_key"), args }
                                if args.len() == 1
                                    && eval_key_operand(&args[0], &vals, key_local, prop, strings)
                                        == Some(KeyVal::TargetStr) =>
                            {
                                Some(KeyVal::Int(prop_index_key))
                            }
                            RValue::Call { func: Callee::Runtime("ts_str_eq"), args } if args.len() == 2 => {
                                match (
                                    eval_key_operand(&args[0], &vals, key_local, prop, strings),
                                    eval_key_operand(&args[1], &vals, key_local, prop, strings),
                                ) {
                                    (Some(KeyVal::TargetStr), Some(KeyVal::TargetStr)) => Some(KeyVal::Bool(true)),
                                    (Some(KeyVal::TargetStr), Some(KeyVal::OtherStr(_)))
                                    | (Some(KeyVal::OtherStr(_)), Some(KeyVal::TargetStr)) => {
                                        Some(KeyVal::Bool(false))
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        if let RValue::Call { func, args } = rv {
                            if !check_call(func, args, &vals, &mut visited_bodies, &mut body_queue, &mut all_cse_pure) {
                                return (false, false);
                            }
                        } else {
                            let (nw, cp) = rv_non_call_purity(rv);
                            if !nw {
                                return (false, false);
                            }
                            all_cse_pure &= cp;
                        }
                        if let Some(v) = new_val {
                            vals.insert(*dst, v);
                        } else {
                            vals.remove(dst);
                        }
                    }
                    StmtKind::Assign(
                        Place::Field { .. } | Place::Index { .. } | Place::Global(_) | Place::Cell(_),
                        _,
                    ) => {
                        return (false, false);
                    }
                }
            }

            let mut push_bb = |next: BlockId, out_vals: &HashMap<LocalId, KeyVal>| {
                match &mut bb_vals[next as usize] {
                    slot @ None => {
                        *slot = Some(out_vals.clone());
                        bb_queue.push(next);
                    }
                    Some(existing) => {
                        let before = existing.len();
                        existing.retain(|k, v| out_vals.get(k) == Some(v));
                        if existing.len() != before {
                            bb_queue.push(next);
                        }
                    }
                }
            };

            match &blk.term {
                Term::Goto(next) => push_bb(*next, &vals),
                Term::If { cond, then, else_ } => {
                    match eval_key_operand(cond, &vals, key_local, prop, strings) {
                        Some(KeyVal::Bool(true)) => push_bb(*then, &vals),
                        Some(KeyVal::Bool(false)) => push_bb(*else_, &vals),
                        _ => {
                            push_bb(*then, &vals);
                            push_bb(*else_, &vals);
                        }
                    }
                }
                Term::Switch { scrutinee, arms, default } => {
                    let chosen = match eval_key_operand(scrutinee, &vals, key_local, prop, strings) {
                        Some(KeyVal::Int(n)) if arms.iter().all(|(c, _)| matches!(c, Const::Int(_))) => Some(
                            arms.iter()
                                .find_map(|(c, target)| matches!(c, Const::Int(v) if *v == n).then_some(*target))
                                .unwrap_or(*default),
                        ),
                        Some(KeyVal::TargetStr) if arms.iter().all(|(c, _)| matches!(c, Const::Str(_))) => Some(
                            arms.iter()
                                .find_map(|(c, target)| match c {
                                    Const::Str(sid) if strings.get(*sid as usize).is_some_and(|s| s == prop) => {
                                        Some(*target)
                                    }
                                    _ => None,
                                })
                                .unwrap_or(*default),
                        ),
                        _ => None,
                    };
                    if let Some(target) = chosen {
                        push_bb(target, &vals);
                    } else {
                        for &(_, target) in arms {
                            push_bb(target, &vals);
                        }
                        push_bb(*default, &vals);
                    }
                }
                Term::Call { func, args, dest, ret, unwind } => {
                    if dest.as_ref().is_some_and(|p| !matches!(p, Place::Local(_))) {
                        return (false, false);
                    }
                    if !check_call(func, args, &vals, &mut visited_bodies, &mut body_queue, &mut all_cse_pure) {
                        return (false, false);
                    }
                    if let Some(u) = unwind {
                        push_bb(*u, &vals);
                    }
                    if let Some(Place::Local(d)) = dest
                        && vals.contains_key(d)
                    {
                        let mut ret_vals = vals;
                        ret_vals.remove(d);
                        push_bb(*ret, &ret_vals);
                    } else {
                        push_bb(*ret, &vals);
                    }
                }
                Term::Return(_) | Term::Resume | Term::Unreachable => {}
                Term::Throw { unwind, .. } => {
                    if let Some(u) = unwind {
                        push_bb(*u, &vals);
                    }
                }
                Term::Await { .. } | Term::Yield { .. } | Term::Park => {
                    return (false, false);
                }
            }
        }
    }

    (true, all_cse_pure)
}

struct BodySummary {
    base_no_write: bool,
    base_cse_pure: bool,
    has_view_prop_read: bool,
    direct_callees: Vec<usize>,
    /// Static callees called with a known constant string in `args[1]` (e.g., `ts.desc.rest_get.0(obj, "value")`).
    key_callees: Vec<(usize, String)>,
    /// Dynamic property-get runtime calls `(is_fn_get, Option<const_prop_name>)`.
    dyn_prop_calls: Vec<(bool, Option<String>)>,
}

struct PurityInfo {
    no_write: HashSet<String>,
    cse_pure_desc_get: HashSet<String>,
    desc_get_ret: HashMap<String, (Ty, crate::ty::Repr)>,
    map_get_global_no_write: bool,
    fn_get_global_no_write: bool,
    all_vt_pread_no_write: bool,
    key_no_write: HashMap<String, (bool, bool)>,
}

impl PurityInfo {
    fn map_get_no_write(&self, prop: Option<&str>) -> bool {
        if self.map_get_global_no_write {
            return true;
        }
        prop.is_some_and(|p| self.key_no_write.get(p).is_some_and(|&(m, _)| m))
    }

    fn fn_get_no_write(&self, prop: Option<&str>) -> bool {
        if self.fn_get_global_no_write {
            return true;
        }
        prop.is_some_and(|p| self.key_no_write.get(p).is_some_and(|&(_, f)| f))
    }
}

fn compute_purity(bodies: &[Body], strings: &[String]) -> PurityInfo {
    let name_to_idx: HashMap<&str, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@'), i))
        .collect();
    let reg = collect_dyn_prop_registry(bodies, &name_to_idx);

    let mut summaries: Vec<BodySummary> = Vec::with_capacity(bodies.len());
    for body in bodies {
        let mut s = BodySummary {
            base_no_write: !body.is_async && !body.is_generator && body.coroutine.is_none(),
            base_cse_pure: !body.is_async && !body.is_generator && body.coroutine.is_none(),
            has_view_prop_read: false,
            direct_callees: Vec::new(),
            key_callees: Vec::new(),
            dyn_prop_calls: Vec::new(),
        };
        if !s.base_no_write {
            summaries.push(s);
            continue;
        }
        let mut seen_direct: HashSet<usize> = HashSet::default();
        let nb = body.blocks.len();
        let mut pred_count = vec![0u32; nb];
        for blk in &body.blocks {
            for succ in blk.term.successors() {
                if (succ as usize) < nb {
                    pred_count[succ as usize] = pred_count[succ as usize].saturating_add(1);
                }
            }
        }
        let mut block_in_req: Vec<Option<ReqRecvState>> = vec![None; nb];
        let mut block_in_unbox: Vec<Option<(LocalId, oxc_span::Span)>> = vec![None; nb];
        let mut order: Vec<usize> = body.rpo().into_iter().map(|b| b as usize).collect();
        if order.len() < nb {
            let mut in_order = vec![false; nb];
            for &bi in &order {
                in_order[bi] = true;
            }
            for (bi, &seen) in in_order.iter().enumerate() {
                if !seen {
                    order.push(bi);
                }
            }
        }

        for bi in order {
            let blk = &body.blocks[bi];
            let mut str_consts: HashMap<LocalId, u32> = HashMap::default();
            let mut unbox_spans: HashMap<LocalId, oxc_span::Span> = HashMap::default();
            if let Some((w, sp)) = block_in_unbox[bi] {
                unbox_spans.insert(w, sp);
            }
            let mut last_req_recv = block_in_req[bi];

            let resolve_str = |op: &Operand, sc: &HashMap<LocalId, u32>| -> Option<String> {
                let sid = match op {
                    Operand::Const(Const::Str(sid)) => Some(*sid),
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => sc.get(l).copied(),
                    _ => None,
                }?;
                strings.get(sid as usize).cloned()
            };

            let mut note_call = |func: &Callee,
                                 args: &[Operand],
                                 dest_local: Option<LocalId>,
                                 call_span: oxc_span::Span,
                                 req: Option<ReqRecvState>,
                                 sc: &HashMap<LocalId, u32>,
                                 s: &mut BodySummary| {
                match func {
                    Callee::Intrinsic(..) => {}
                    Callee::Native(sig) => {
                        let nw = sig.flags.has(crate::ty::NativeFlags::PURE)
                            || sig.flags.has(crate::ty::NativeFlags::READONLY);
                        s.base_no_write &= nw;
                        s.base_cse_pure &= sig.flags.has(crate::ty::NativeFlags::PURE);
                    }
                    Callee::Static(name) | Callee::Lambda { func: name, .. } => {
                        let bare = name.trim_start_matches('@');
                        if is_emit_only_pure_static(bare) {
                            return;
                        }
                        if let Some(&ci) = name_to_idx.get(bare) {
                            if args.len() >= 2
                                && bodies[ci].params.len() >= 2
                                && let Some(prop) = resolve_str(&args[1], sc)
                            {
                                s.key_callees.push((ci, prop));
                            } else if seen_direct.insert(ci) {
                                s.direct_callees.push(ci);
                            }
                        } else {
                            s.base_no_write = false;
                            s.base_cse_pure = false;
                        }
                    }
                    Callee::Runtime(_) if is_typed_map_own_get(func, args, &body.locals) => {}
                    Callee::Runtime(rt) if is_map_prop_get_rt(rt) => {
                        let prop = args.get(1).and_then(|a| resolve_str(a, sc));
                        s.dyn_prop_calls.push((false, prop));
                    }
                    Callee::Runtime(rt) if is_fn_prop_get_rt(rt) => {
                        let prop = args.get(1).and_then(|a| resolve_str(a, sc));
                        s.dyn_prop_calls.push((true, prop));
                    }
                    Callee::Runtime(rt) => {
                        s.base_no_write &= rt_is_no_write_direct(rt);
                        s.base_cse_pure &= rt_is_cse_pure_direct(rt);
                    }
                    Callee::Bound { .. }
                        if is_view_prop_read_bound(func, args, dest_local, call_span, req, &body.locals) =>
                    {
                        s.has_view_prop_read = true;
                        s.base_cse_pure = false;
                    }
                    Callee::Closure(_)
                    | Callee::Virtual { .. }
                    | Callee::Bound { .. }
                    | Callee::Foreign { .. } => {
                        s.base_no_write = false;
                        s.base_cse_pure = false;
                    }
                }
            };

            for stmt in &blk.stmts {
                match &stmt.kind {
                    StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => {
                        unbox_spans.remove(l);
                        if last_req_recv.is_some_and(|r| r.witness == *l) {
                            last_req_recv = None;
                        }
                    }
                    StmtKind::Dup(o) | StmtKind::Drop(o) => {
                        if let Operand::Move(Place::Local(l)) = o {
                            unbox_spans.remove(l);
                            if last_req_recv.is_some_and(|r| r.witness == *l) {
                                last_req_recv = None;
                            }
                        }
                    }
                    StmtKind::Eval(rv) => {
                        if matches!(rv, RValue::Use(Operand::Const(Const::Undef))) {
                            continue;
                        }
                        if let RValue::Call { func, args } = rv {
                            note_call(func, args, None, stmt.span, last_req_recv, &str_consts, &mut s);
                            last_req_recv = req_recv_arg(func, args).map(|w| ReqRecvState {
                                witness: w,
                                req_span: stmt.span,
                                unbox_span: unbox_spans.get(&w).copied(),
                            });
                        } else {
                            let (nw, cp) = rv_non_call_purity(rv);
                            s.base_no_write &= nw;
                            s.base_cse_pure &= cp;
                            last_req_recv = None;
                        }
                    }
                    StmtKind::Assign(Place::Local(dst), rv) => {
                        if let RValue::Call { func, args } = rv {
                            note_call(func, args, Some(*dst), stmt.span, last_req_recv, &str_consts, &mut s);
                        } else {
                            let (nw, cp) = rv_non_call_purity(rv);
                            s.base_no_write &= nw;
                            s.base_cse_pure &= cp;
                        }
                        if let RValue::Use(Operand::Const(Const::Str(sid))) = rv {
                            str_consts.insert(*dst, *sid);
                        } else if let RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                            | RValue::Load(Place::Local(src)) = rv
                            && let Some(&sid) = str_consts.get(src)
                        {
                            str_consts.insert(*dst, sid);
                        } else {
                            str_consts.remove(dst);
                        }
                        if let RValue::Call { func, .. } = rv
                            && is_view_unbox_callee(func)
                        {
                            unbox_spans.insert(*dst, stmt.span);
                        } else if let RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                            | RValue::Load(Place::Local(src)) = rv
                            && let Some(&sp) = unbox_spans.get(src)
                        {
                            unbox_spans.insert(*dst, sp);
                        } else {
                            unbox_spans.remove(dst);
                        }
                        last_req_recv = advance_req_recv_view_of(last_req_recv, *dst, rv, stmt.span);
                    }
                    StmtKind::Assign(
                        Place::Field { .. } | Place::Index { .. } | Place::Global(_) | Place::Cell(_),
                        _,
                    ) => {
                        s.base_no_write = false;
                        s.base_cse_pure = false;
                        last_req_recv = None;
                    }
                }
                if !s.base_no_write {
                    break;
                }
            }
            if !s.base_no_write {
                break;
            }
            match &blk.term {
                Term::Goto(next) => {
                    if (*next as usize) < nb && pred_count[*next as usize] == 1 {
                        block_in_req[*next as usize] = last_req_recv;
                    }
                }
                Term::Call { func, args, dest, ret, .. } => {
                    if dest.as_ref().is_some_and(|p| !matches!(p, Place::Local(_))) {
                        s.base_no_write = false;
                        s.base_cse_pure = false;
                    } else {
                        let dest_local = match dest {
                            Some(Place::Local(d)) => Some(*d),
                            _ => None,
                        };
                        note_call(func, args, dest_local, blk.span, last_req_recv, &str_consts, &mut s);
                        if (*ret as usize) < nb && pred_count[*ret as usize] == 1 {
                            if dest.is_none()
                                && let Some(w) = req_recv_arg(func, args)
                            {
                                block_in_req[*ret as usize] = Some(ReqRecvState {
                                    witness: w,
                                    req_span: blk.span,
                                    unbox_span: unbox_spans.get(&w).copied(),
                                });
                            }
                            if let Some(dst) = dest_local
                                && is_view_unbox_callee(func)
                            {
                                block_in_unbox[*ret as usize] = Some((dst, blk.span));
                            }
                        }
                    }
                }
                Term::Await { .. } | Term::Yield { .. } | Term::Park => {
                    s.base_no_write = false;
                    s.base_cse_pure = false;
                }
                _ => {}
            }
            if !s.base_no_write {
                break;
            }
        }
        summaries.push(s);
    }

    let n = bodies.len();
    let mut no_write_vec = vec![false; n];
    let mut cse_pure_vec = vec![false; n];

    let empty_map_pure = !reg.map_opaque && reg.map_callbacks.is_empty();
    let empty_fn_pure = !reg.fn_opaque && reg.fn_callbacks.is_empty() && (!reg.fn_calls_map || empty_map_pure);

    // Phase 1: fixed-point over bodies without resolving non-empty dynamic property callbacks.
    for _ in 0..32 {
        let mut changed = false;
        for (i, s) in summaries.iter().enumerate() {
            if !s.base_no_write || (no_write_vec[i] && (cse_pure_vec[i] || !s.base_cse_pure)) {
                continue;
            }
            if !no_write_vec[i]
                && !s.has_view_prop_read
                && s.direct_callees.iter().all(|&c| no_write_vec[c])
                && s.key_callees.iter().all(|&(c, _)| no_write_vec[c])
                && s.dyn_prop_calls
                    .iter()
                    .all(|&(is_fn, _)| if is_fn { empty_fn_pure } else { empty_map_pure })
            {
                no_write_vec[i] = true;
                changed = true;
            }
            if s.base_cse_pure
                && !cse_pure_vec[i]
                && s.direct_callees.iter().all(|&c| cse_pure_vec[c])
                && s.key_callees.iter().all(|&(c, _)| cse_pure_vec[c])
                && s.dyn_prop_calls
                    .iter()
                    .all(|&(is_fn, _)| if is_fn { empty_fn_pure } else { empty_map_pure })
            {
                cse_pure_vec[i] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Phase 2: evaluate per-key purity for dynamic property lookups & key-dispatched helpers
    // (e.g., `ts.desc.get.<N>` calling `ts_unknown_member(obj, "value")` and `ts.desc.rest_get.0(obj, "value")`).
    let mut dyn_key_cache: HashMap<(bool, String), (bool, bool)> = HashMap::default();
    let mut callee_key_cache: HashMap<(usize, String), (bool, bool)> = HashMap::default();
    let prop_get_bodies: Vec<usize> = bodies
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let bare = b.name.trim_start_matches('@');
            (bare.starts_with("ts.property.get.") && b.params.len() >= 2 && b.ret.0 == Ty::Unknown)
                .then_some(i)
        })
        .collect();
    let key_ctx = KeyPureCtx {
        bodies,
        name_to_idx: &name_to_idx,
        strings,
        reg: &reg,
        no_write_vec: &no_write_vec,
        cse_pure_vec: &cse_pure_vec,
        prop_get_bodies: &prop_get_bodies,
    };

    for s in &summaries {
        if !s.base_no_write {
            continue;
        }
        for &(is_fn, ref prop_opt) in &s.dyn_prop_calls {
            let Some(prop) = prop_opt else { continue };
            let key = (is_fn, prop.clone());
            if dyn_key_cache.contains_key(&key) {
                continue;
            }
            let ans = if is_fn {
                if reg.fn_opaque || (reg.fn_calls_map && reg.map_opaque) {
                    (false, false)
                } else {
                    let mut starts = reg.fn_callbacks.clone();
                    if reg.fn_calls_map {
                        starts.extend_from_slice(&reg.map_callbacks);
                    }
                    check_key_pure(&key_ctx, &starts, prop)
                }
            } else if reg.map_opaque {
                (false, false)
            } else {
                check_key_pure(&key_ctx, &reg.map_callbacks, prop)
            };
            dyn_key_cache.insert(key, ans);
        }
        for (ci, prop) in &s.key_callees {
            if no_write_vec[*ci] && cse_pure_vec[*ci] {
                continue;
            }
            let key = (*ci, prop.clone());
            if callee_key_cache.contains_key(&key) {
                continue;
            }
            let ans = check_key_pure(&key_ctx, &[*ci], prop);
            callee_key_cache.insert(key, ans);
        }
    }

    // Phase 3: fixed-point incorporating per-key purity results.
    for _ in 0..32 {
        let mut changed = false;
        let map_global_nw = !reg.map_opaque && reg.map_callbacks.iter().all(|&c| no_write_vec[c]);
        let map_global_cp = !reg.map_opaque && reg.map_callbacks.iter().all(|&c| cse_pure_vec[c]);
        let fn_global_nw = !reg.fn_opaque
            && reg.fn_callbacks.iter().all(|&c| no_write_vec[c])
            && (!reg.fn_calls_map || map_global_nw);
        let fn_global_cp = !reg.fn_opaque
            && reg.fn_callbacks.iter().all(|&c| cse_pure_vec[c])
            && (!reg.fn_calls_map || map_global_cp);

        for (i, s) in summaries.iter().enumerate() {
            if !s.base_no_write || (no_write_vec[i] && (cse_pure_vec[i] || !s.base_cse_pure)) {
                continue;
            }
            if !no_write_vec[i]
                && !s.has_view_prop_read
                && s.direct_callees.iter().all(|&c| no_write_vec[c])
                && s.key_callees.iter().all(|(c, prop)| {
                    no_write_vec[*c] || callee_key_cache.get(&(*c, prop.clone())).is_some_and(|&(nw, _)| nw)
                })
                && s.dyn_prop_calls.iter().all(|(is_fn, prop_opt)| {
                    if *is_fn && fn_global_nw || !*is_fn && map_global_nw {
                        true
                    } else if let Some(prop) = prop_opt {
                        dyn_key_cache.get(&(*is_fn, prop.clone())).is_some_and(|&(nw, _)| nw)
                    } else {
                        false
                    }
                })
            {
                no_write_vec[i] = true;
                changed = true;
            }
            if s.base_cse_pure
                && !cse_pure_vec[i]
                && s.direct_callees.iter().all(|&c| cse_pure_vec[c])
                && s.key_callees.iter().all(|(c, prop)| {
                    cse_pure_vec[*c] || callee_key_cache.get(&(*c, prop.clone())).is_some_and(|&(_, cp)| cp)
                })
                && s.dyn_prop_calls.iter().all(|(is_fn, prop_opt)| {
                    if *is_fn && fn_global_cp || !*is_fn && map_global_cp {
                        true
                    } else if let Some(prop) = prop_opt {
                        dyn_key_cache.get(&(*is_fn, prop.clone())).is_some_and(|&(_, cp)| cp)
                    } else {
                        false
                    }
                })
            {
                cse_pure_vec[i] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Phase 4: coinductively check whether every `PropertyAccess::Read` witness
    // entry (`vt.pread.*` and its absent/refusal/opaque stubs) is `no_write`.
    let mut nw_with_vpr = no_write_vec.clone();
    for _ in 0..32 {
        let mut changed = false;
        let map_global_nw = !reg.map_opaque && reg.map_callbacks.iter().all(|&c| nw_with_vpr[c]);
        let fn_global_nw = !reg.fn_opaque
            && reg.fn_callbacks.iter().all(|&c| nw_with_vpr[c])
            && (!reg.fn_calls_map || map_global_nw);
        for (i, s) in summaries.iter().enumerate() {
            if !s.base_no_write || nw_with_vpr[i] {
                continue;
            }
            if s.direct_callees.iter().all(|&c| nw_with_vpr[c])
                && s.key_callees.iter().all(|(c, prop)| {
                    nw_with_vpr[*c]
                        || callee_key_cache.get(&(*c, prop.clone())).is_some_and(|&(nw, _)| nw)
                })
                && s.dyn_prop_calls.iter().all(|(is_fn, prop_opt)| {
                    if *is_fn && fn_global_nw || !*is_fn && map_global_nw {
                        true
                    } else if let Some(prop) = prop_opt {
                        dyn_key_cache.get(&(*is_fn, prop.clone())).is_some_and(|&(nw, _)| nw)
                    } else {
                        false
                    }
                })
            {
                nw_with_vpr[i] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let all_vt_pread_no_write = bodies
        .iter()
        .enumerate()
        .filter(|(_, b)| is_vt_prop_read_body(b))
        .all(|(i, _)| nw_with_vpr[i]);
    if all_vt_pread_no_write {
        no_write_vec = nw_with_vpr;
    }

    let map_get_global_no_write = !reg.map_opaque && reg.map_callbacks.iter().all(|&c| no_write_vec[c]);
    let fn_get_global_no_write = !reg.fn_opaque
        && reg.fn_callbacks.iter().all(|&c| no_write_vec[c])
        && (!reg.fn_calls_map || map_get_global_no_write);

    let mut key_no_write: HashMap<String, (bool, bool)> = HashMap::default();
    for ((is_fn, prop), (nw, _)) in dyn_key_cache {
        let entry = key_no_write.entry(prop).or_insert((false, false));
        if is_fn {
            entry.1 |= nw;
        } else {
            entry.0 |= nw;
        }
    }

    let mut no_write = HashSet::default();
    let mut cse_pure_desc_get = HashSet::default();
    let mut desc_get_ret = HashMap::default();
    for (i, body) in bodies.iter().enumerate() {
        let bare = body.name.trim_start_matches('@');
        if no_write_vec[i] {
            no_write.insert(bare.to_string());
        }
        if cse_pure_vec[i] && bare.starts_with("ts.desc.get.") && body.params.len() == 1 {
            cse_pure_desc_get.insert(bare.to_string());
            desc_get_ret.insert(bare.to_string(), body.ret.clone());
        }
    }

    PurityInfo {
        no_write,
        cse_pure_desc_get,
        desc_get_ret,
        map_get_global_no_write,
        fn_get_global_no_write,
        all_vt_pread_no_write,
        key_no_write,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MapStrKey {
    Local(LocalId),
    Str(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ReadKey {
    Field { base: LocalId, index: u32, owner: FieldOwner },
    UnboxedField { base: LocalId, ty: Ty, slot: u8, index: u32, owner: FieldOwner },
    DescGet { base: LocalId, func: String },
    MapSlotStr { map: LocalId, key: MapStrKey },
    MapGetStrUnknownOwn { map: LocalId, key: MapStrKey },
}

impl ReadKey {
    fn uses_local(&self, l: LocalId) -> bool {
        match self {
            ReadKey::Field { base, .. }
            | ReadKey::UnboxedField { base, .. }
            | ReadKey::DescGet { base, .. } => *base == l,
            ReadKey::MapSlotStr { map, key } | ReadKey::MapGetStrUnknownOwn { map, key } => {
                *map == l || matches!(key, MapStrKey::Local(k) if *k == l)
            }
        }
    }

    fn map_root(&self) -> Option<LocalId> {
        match self {
            ReadKey::MapSlotStr { map, .. } => Some(*map),
            _ => None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
struct CseState {
    reads: HashMap<ReadKey, LocalId>,
    copies: HashMap<LocalId, LocalId>,
    unboxed: HashMap<LocalId, (LocalId, Ty, u8)>,
    str_consts: HashMap<LocalId, u32>,
    unbox_spans: HashMap<LocalId, oxc_span::Span>,
    last_req_recv: Option<ReqRecvState>,
}

impl CseState {
    fn root(&self, mut l: LocalId) -> LocalId {
        for _ in 0..16 {
            let Some(&next) = self.copies.get(&l) else {
                break;
            };
            if next == l {
                break;
            }
            l = next;
        }
        l
    }

    fn invalidate_local(&mut self, l: LocalId) {
        self.reads.retain(|k, &mut v| v != l && !k.uses_local(l));
        self.copies.retain(|&dst, &mut src| dst != l && src != l);
        self.unboxed.retain(|&raw, &mut (base, _, _)| raw != l && base != l);
        self.str_consts.remove(&l);
        self.unbox_spans.remove(&l);
        if self.last_req_recv.is_some_and(|r| r.witness == l) {
            self.last_req_recv = None;
        }
    }

    fn invalidate_memory(&mut self) {
        self.reads.clear();
    }

    fn intersect(&mut self, other: &CseState) -> bool {
        let old_len = self.reads.len()
            + self.copies.len()
            + self.unboxed.len()
            + self.str_consts.len()
            + self.unbox_spans.len();
        let old_req = self.last_req_recv;
        self.reads.retain(|k, v| other.reads.get(k) == Some(v));
        self.copies.retain(|k, v| other.copies.get(k) == Some(v));
        self.unboxed.retain(|k, v| other.unboxed.get(k) == Some(v));
        self.str_consts.retain(|k, v| other.str_consts.get(k) == Some(v));
        self.unbox_spans.retain(|k, v| other.unbox_spans.get(k) == Some(v));
        if self.last_req_recv != other.last_req_recv {
            self.last_req_recv = None;
        }
        let new_len = self.reads.len()
            + self.copies.len()
            + self.unboxed.len()
            + self.str_consts.len()
            + self.unbox_spans.len();
        new_len != old_len || self.last_req_recv != old_req
    }
}

fn merge_cse_state(slot: &mut Option<CseState>, incoming: &CseState) -> bool {
    match slot {
        None => {
            *slot = Some(incoming.clone());
            true
        }
        Some(existing) => existing.intersect(incoming),
    }
}

fn plain_cse_local(locals: &[LocalDecl], l: LocalId) -> bool {
    let d = &locals[l as usize];
    !d.boxed && !d.cell && d.borrows.is_none() && d.group.is_none() && d.region.is_none()
}

/// Local eligible to hold a `ts_map_slot_str` raw slot pointer: either a
/// `slot_temp` (`boxed = true, cell = false`, borrowing the map) or a plain
/// pointer temp (`boxed = false, cell = false, borrows = None`).
fn slot_cse_local(locals: &[LocalDecl], l: LocalId) -> bool {
    let d = &locals[l as usize];
    !d.cell && d.group.is_none() && d.region.is_none() && (d.boxed || d.borrows.is_none())
}

fn plain_base_local(locals: &[LocalDecl], l: LocalId) -> bool {
    let d = &locals[l as usize];
    !d.boxed && !d.cell
}

fn invalidate_moved_operand(op: &Operand, state: &mut CseState) {
    if let Operand::Move(Place::Local(l)) = op {
        state.invalidate_local(*l);
    }
}

fn invalidate_moved_in_rvalue(rv: &RValue, state: &mut CseState) {
    crate::mir::rvalue_reads(rv, &mut |o| invalidate_moved_operand(o, state));
}

fn callee_is_no_write(
    func: &Callee,
    args: &[Operand],
    locals: &[LocalDecl],
    purity: &PurityInfo,
    strings: &[String],
) -> bool {
    match func {
        Callee::Intrinsic(..) => true,
        Callee::Native(sig) => {
            sig.flags.has(crate::ty::NativeFlags::PURE) || sig.flags.has(crate::ty::NativeFlags::READONLY)
        }
        Callee::Static(name) | Callee::Lambda { func: name, .. } => {
            let bare = name.trim_start_matches('@');
            is_emit_only_pure_static(bare) || purity.no_write.contains(bare)
        }
        Callee::Runtime(_) if is_typed_map_own_get(func, args, locals) => true,
        Callee::Runtime(rt) if is_map_prop_get_rt(rt) => {
            let prop = args.get(1).and_then(|a| match a {
                Operand::Const(Const::Str(sid)) => strings.get(*sid as usize).map(String::as_str),
                _ => None,
            });
            purity.map_get_no_write(prop)
        }
        Callee::Runtime(rt) if is_fn_prop_get_rt(rt) => {
            let prop = args.get(1).and_then(|a| match a {
                Operand::Const(Const::Str(sid)) => strings.get(*sid as usize).map(String::as_str),
                _ => None,
            });
            purity.fn_get_no_write(prop)
        }
        Callee::Runtime(rt) => rt_is_no_write_direct(rt),
        Callee::Closure(_) | Callee::Virtual { .. } | Callee::Bound { .. } | Callee::Foreign { .. } => false,
    }
}

fn rv_may_write_memory(rv: &RValue, locals: &[LocalDecl], purity: &PurityInfo, strings: &[String]) -> bool {
    match rv {
        RValue::Call { func, args } => !callee_is_no_write(func, args, locals, purity, strings),
        _ => !rv_non_call_purity(rv).0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadScope {
    None,
    One(BlockId),
    Many,
}

fn compute_read_scopes(body: &Body) -> Vec<ReadScope> {
    let mut scopes = vec![ReadScope::None; body.locals.len()];
    let mut note = |l: LocalId, b: BlockId| {
        let slot = &mut scopes[l as usize];
        *slot = match *slot {
            ReadScope::None => ReadScope::One(b),
            ReadScope::One(prev) if prev == b => ReadScope::One(b),
            _ => ReadScope::Many,
        };
    };
    for (bi, blk) in body.blocks.iter().enumerate() {
        let bid = bi as BlockId;
        for stmt in &blk.stmts {
            for l in crate::mir::statement_effects(&stmt.kind).0 {
                note(l, bid);
            }
        }
        for l in crate::mir::terminator_reads(&blk.term) {
            note(l, bid);
        }
    }
    scopes
}

fn read_only_inside(scopes: &[ReadScope], l: LocalId, b: BlockId) -> bool {
    match scopes[l as usize] {
        ReadScope::None => true,
        ReadScope::One(x) => x == b,
        ReadScope::Many => false,
    }
}

struct IterFastDiamond {
    base: LocalId,
    getter: String,
    out: LocalId,
    hit: BlockId,
    miss: BlockId,
    miss_ret: Option<BlockId>,
    join: BlockId,
}

/// Recognises the `iter_step_fast` guarded read diamond emitted by `build/member.rs`:
/// `is_step = DescIs(base, Exact(Shape(sid))); if is_step -> hit else miss`,
/// where `hit` loads a field of `Shape(sid)` into `out` and jumps to `join`, and
/// `miss` calls a pure `ts.desc.get.<K>(base)` into `out` and jumps to `join`.
fn match_iter_step_diamond(
    body: &Body,
    bb_check: BlockId,
    end_state: &CseState,
    preds: &[Vec<BlockId>],
    scopes: &[ReadScope],
    purity: &PurityInfo,
) -> Option<IterFastDiamond> {
    let blk = &body.blocks[bb_check as usize];
    let Term::If { cond, then: hit, else_: miss } = &blk.term else {
        return None;
    };
    let (hit, miss) = (*hit, *miss);
    if hit == miss || hit == bb_check || miss == bb_check {
        return None;
    }
    if preds[hit as usize].len() != 1 || preds[miss as usize].len() != 1 {
        return None;
    }
    let hit_blk = &body.blocks[hit as usize];
    let miss_blk = &body.blocks[miss as usize];
    if hit_blk.catches || miss_blk.catches {
        return None;
    }
    let (Operand::Copy(Place::Local(cond_l)) | Operand::Move(Place::Local(cond_l))) = cond else {
        return None;
    };
    let cond_l = *cond_l;

    // Locate the `DescIs(desc_base, Exact(Shape(sid)))` defining `cond_l` in `bb_check`,
    // ensuring `desc_base` is not overwritten or moved between `DescIs` and `Term::If`.
    let mut found_desc: Option<(LocalId, u32)> = None;
    let mut touched_after: Vec<LocalId> = Vec::new();
    for stmt in blk.stmts.iter().rev() {
        if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind
            && *l == cond_l
        {
            if let RValue::DescIs {
                value: Operand::Copy(Place::Local(desc_base)),
                ask: DescAsk::Exact(Ty::Shape(sid)),
                ..
            } = rv
                && !touched_after.contains(desc_base)
            {
                found_desc = Some((*desc_base, *sid));
            }
            break;
        }
        match &stmt.kind {
            StmtKind::Assign(Place::Local(l), rv) => {
                touched_after.push(*l);
                crate::mir::rvalue_reads(rv, &mut |o| {
                    if let Operand::Move(Place::Local(m)) = o {
                        touched_after.push(*m);
                    }
                });
            }
            StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => touched_after.push(*l),
            StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => {
                crate::mir::rvalue_reads(rv, &mut |o| {
                    if let Operand::Move(Place::Local(m)) = o {
                        touched_after.push(*m);
                    }
                });
            }
            StmtKind::Dup(_) | StmtKind::Drop(_) => {}
        }
    }
    let (desc_base, sid) = found_desc?;
    if !plain_base_local(&body.locals, desc_base) {
        return None;
    }
    let base = end_state.root(desc_base);
    if !plain_base_local(&body.locals, base) || touched_after.contains(&base) {
        return None;
    }

    // Validate `miss`: calls a `cse_pure` `ts.desc.get.<K>(base)` into `out` and jumps to `join`.
    let mut miss_copies: HashMap<LocalId, LocalId> = HashMap::default();
    let resolve_miss_arg = |op: &Operand, mc: &HashMap<LocalId, LocalId>| -> Option<LocalId> {
        let Operand::Copy(Place::Local(l)) = op else {
            return None;
        };
        let l = mc.get(l).copied().unwrap_or(*l);
        if !plain_base_local(&body.locals, l) {
            return None;
        }
        Some(end_state.root(l))
    };

    let mut miss_call: Option<(String, LocalId)> = None;
    let mut miss_written: Vec<LocalId> = Vec::new();
    for stmt in &miss_blk.stmts {
        match &stmt.kind {
            StmtKind::StorageLive(l) | StmtKind::StorageDead(l)
                if *l != base && *l != desc_base =>
            {
                miss_written.push(*l);
            }
            StmtKind::Assign(Place::Local(dst), RValue::Use(Operand::Copy(Place::Local(src))))
                if *dst != base && *dst != desc_base =>
            {
                let src_r = miss_copies.get(src).copied().unwrap_or(*src);
                miss_copies.insert(*dst, src_r);
                miss_written.push(*dst);
            }
            StmtKind::Assign(Place::Local(dst), RValue::Call { func: Callee::Static(gname), args })
                if miss_call.is_none() && args.len() == 1 =>
            {
                let bare = gname.trim_start_matches('@');
                if !purity.cse_pure_desc_get.contains(bare) {
                    return None;
                }
                if resolve_miss_arg(&args[0], &miss_copies) != Some(base) {
                    return None;
                }
                miss_call = Some((bare.to_string(), *dst));
                miss_written.push(*dst);
            }
            _ => return None,
        }
    }

    let Term::Goto(hit_join) = hit_blk.term else {
        return None;
    };

    let (getter, out, join, miss_ret, call_dst_opt, mr_written) = match (&miss_blk.term, miss_call) {
        (Term::Goto(join), Some((getter, out))) => {
            if *join != hit_join {
                return None;
            }
            (getter, out, *join, None, None, Vec::new())
        }
        (
            Term::Call {
                func: Callee::Static(gname),
                args,
                dest: Some(Place::Local(call_dst)),
                ret: miss_next,
                ..
            },
            None,
        ) if args.len() == 1 => {
            let bare = gname.trim_start_matches('@');
            if !purity.cse_pure_desc_get.contains(bare) {
                return None;
            }
            if resolve_miss_arg(&args[0], &miss_copies) != Some(base) {
                return None;
            }
            if *miss_next == hit_join {
                (bare.to_string(), *call_dst, hit_join, None, Some(*call_dst), Vec::new())
            } else {
                // Inside `try` blocks, `miss` calls into a temp and returns to a 1-block
                // `miss_ret` trampoline copying `tmp -> out` before jumping to `hit_join`.
                let mr = *miss_next;
                if mr == bb_check || mr == hit || mr == miss || mr == hit_join {
                    return None;
                }
                if preds[mr as usize].len() != 1 {
                    return None;
                }
                let mr_blk = &body.blocks[mr as usize];
                if mr_blk.catches || !matches!(mr_blk.term, Term::Goto(j) if j == hit_join) {
                    return None;
                }
                let mut cur_val = *call_dst;
                let mut mr_written: Vec<LocalId> = Vec::new();
                for stmt in &mr_blk.stmts {
                    match &stmt.kind {
                        StmtKind::StorageLive(l) | StmtKind::StorageDead(l)
                            if *l != base && *l != desc_base => {}
                        StmtKind::Assign(
                            Place::Local(dst),
                            RValue::Use(
                                Operand::Copy(Place::Local(src))
                                | Operand::Move(Place::Local(src)),
                            )
                            | RValue::Load(Place::Local(src)),
                        ) if *dst != base
                            && *dst != desc_base
                            && *src == cur_val
                            && body.locals[*dst as usize].ty == body.locals[cur_val as usize].ty
                            && body.locals[*dst as usize].repr
                                == body.locals[cur_val as usize].repr =>
                        {
                            cur_val = *dst;
                            mr_written.push(*dst);
                        }
                        _ => return None,
                    }
                }
                (bare.to_string(), cur_val, hit_join, Some(mr), Some(*call_dst), mr_written)
            }
        }
        _ => return None,
    };

    if join == hit || join == miss || join == bb_check || out == base || out == desc_base {
        return None;
    }
    if !plain_cse_local(&body.locals, out) {
        return None;
    }
    let ret_ty = purity.desc_get_ret.get(&getter)?;
    if body.locals[out as usize].ty != ret_ty.0 || body.locals[out as usize].repr != ret_ty.1 {
        return None;
    }
    // Any temp local written in `miss` or `miss_ret` besides `out` must not escape its block.
    if miss_written.iter().any(|&l| l != out && !read_only_inside(scopes, l, miss)) {
        return None;
    }
    if let Some(cd) = call_dst_opt
        && cd != out
    {
        let mr = miss_ret?;
        if !read_only_inside(scopes, cd, mr) {
            return None;
        }
    }
    if let Some(mr) = miss_ret
        && mr_written.iter().any(|&l| l != out && !read_only_inside(scopes, l, mr))
    {
        return None;
    }

    // Validate `hit`: pure load of `Shape(sid)` field into `out`, ending in `Term::Goto(join)`.
    let mut hit_loaded_shape = false;
    let mut hit_wrote_out = false;
    let mut hit_written: Vec<LocalId> = Vec::new();
    for stmt in &hit_blk.stmts {
        match &stmt.kind {
            StmtKind::StorageLive(l) | StmtKind::StorageDead(l)
                if *l != base && *l != desc_base && *l != out => {}
            StmtKind::Assign(Place::Local(dst), rv) => {
                let allowed = match rv {
                    RValue::SumGet { .. }
                    | RValue::Use(_)
                    | RValue::SumNew { .. }
                    | RValue::Box(..)
                    | RValue::Unbox(..)
                    | RValue::Cast { .. }
                    | RValue::Binary(..)
                    | RValue::Unary(..)
                    | RValue::ToBits(_)
                    | RValue::FromBits(..)
                    | RValue::IfaceNew { .. }
                    | RValue::SumRetag { .. } => true,
                    RValue::Load(Place::Field { owner: FieldOwner::Shape(fsid), .. }) => {
                        if *fsid == sid {
                            hit_loaded_shape = true;
                        }
                        true
                    }
                    RValue::Load(Place::Local(_)) => true,
                    _ => false,
                };
                if !allowed {
                    return None;
                }
                let mut has_move_of_outer = false;
                crate::mir::rvalue_reads(rv, &mut |o| {
                    if let Operand::Move(Place::Local(l)) = o
                        && !hit_written.contains(l)
                    {
                        has_move_of_outer = true;
                    }
                });
                if has_move_of_outer {
                    return None;
                }
                if *dst == base || *dst == desc_base {
                    return None;
                }
                if *dst == out {
                    hit_wrote_out = true;
                }
                hit_written.push(*dst);
            }
            _ => return None,
        }
    }
    if !hit_loaded_shape || !hit_wrote_out {
        return None;
    }
    if hit_written.iter().any(|&l| l != out && !read_only_inside(scopes, l, hit)) {
        return None;
    }

    Some(IterFastDiamond { base, getter, out, hit, miss, miss_ret, join })
}

fn map_str_key_of_operand(op: &Operand, state: &CseState, locals: &[LocalDecl]) -> Option<MapStrKey> {
    match op {
        Operand::Const(Const::Str(sid)) => Some(MapStrKey::Str(*sid)),
        Operand::Copy(Place::Local(l)) => {
            if !plain_base_local(locals, *l) {
                return None;
            }
            if let Some(&sid) = state.str_consts.get(l) {
                Some(MapStrKey::Str(sid))
            } else {
                let r = state.root(*l);
                if let Some(&sid) = state.str_consts.get(&r) {
                    Some(MapStrKey::Str(sid))
                } else {
                    Some(MapStrKey::Local(r))
                }
            }
        }
        _ => None,
    }
}

fn read_key_of_call(
    func: &Callee,
    args: &[Operand],
    state: &CseState,
    locals: &[LocalDecl],
    purity: &PurityInfo,
) -> Option<ReadKey> {
    match (func, args) {
        (Callee::Static(name), [Operand::Copy(Place::Local(base))]) => {
            let bare = name.trim_start_matches('@');
            if !purity.cse_pure_desc_get.contains(bare) || !plain_base_local(locals, *base) {
                return None;
            }
            Some(ReadKey::DescGet { base: state.root(*base), func: bare.to_string() })
        }
        (Callee::Runtime("ts_map_slot_str"), [Operand::Copy(Place::Local(map)), key_op]) => {
            if !plain_base_local(locals, *map) {
                return None;
            }
            let key = map_str_key_of_operand(key_op, state, locals)?;
            Some(ReadKey::MapSlotStr { map: state.root(*map), key })
        }
        (Callee::Runtime("ts_map_get_str_unknown_own"), [Operand::Copy(Place::Local(map)), key_op]) => {
            if !plain_base_local(locals, *map)
                || !matches!(locals[*map as usize].ty.inner(), Ty::Map(..))
            {
                return None;
            }
            let key = map_str_key_of_operand(key_op, state, locals)?;
            Some(ReadKey::MapGetStrUnknownOwn { map: state.root(*map), key })
        }
        _ => None,
    }
}

fn read_key_of_rvalue(
    rv: &RValue,
    state: &CseState,
    locals: &[LocalDecl],
    purity: &PurityInfo,
) -> Option<ReadKey> {
    match rv {
        RValue::Load(Place::Field { base, index, owner }) => {
            if !plain_base_local(locals, *base) {
                return None;
            }
            if let Some((ub_base, ub_ty, ub_slot)) = state.unboxed.get(base) {
                Some(ReadKey::UnboxedField {
                    base: *ub_base,
                    ty: ub_ty.clone(),
                    slot: *ub_slot,
                    index: *index,
                    owner: owner.clone(),
                })
            } else {
                Some(ReadKey::Field { base: state.root(*base), index: *index, owner: owner.clone() })
            }
        }
        RValue::Call { func, args } => read_key_of_call(func, args, state, locals, purity),
        _ => None,
    }
}

fn compatible_cached_for(locals: &[LocalDecl], dst: LocalId, prev: LocalId, key: &ReadKey) -> bool {
    let eligible = match key {
        ReadKey::MapSlotStr { .. } => {
            slot_cse_local(locals, dst)
                && slot_cse_local(locals, prev)
                && locals[dst as usize].boxed == locals[prev as usize].boxed
        }
        _ => plain_cse_local(locals, dst) && plain_cse_local(locals, prev),
    };
    eligible
        && locals[dst as usize].ty == locals[prev as usize].ty
        && locals[dst as usize].repr == locals[prev as usize].repr
}

/// Advances `state` across one statement. Returns `Some((prev_dst, map_root))` if
/// the statement is a redundant pure read that can be replaced by
/// `Copy(Local(prev_dst))` (updating `borrows` to `map_root` for `slot_temp`s).
fn step_stmt_cse(
    stmt: &Stmt,
    state: &mut CseState,
    locals: &[LocalDecl],
    purity: &PurityInfo,
    strings: &[String],
) -> Option<(LocalId, Option<LocalId>)> {
    match &stmt.kind {
        StmtKind::StorageLive(l) => {
            state.invalidate_local(*l);
            None
        }
        StmtKind::StorageDead(l) => {
            let l = *l;
            // If a live plain copy alias holds the same value as `l`, rebind
            // cached read values and copy chains from `l` to that alias before
            // invalidating `l`.
            let alias = state
                .copies
                .iter()
                .filter_map(|(&dst, &src)| {
                    (src == l
                        && dst != l
                        && plain_cse_local(locals, dst)
                        && locals[dst as usize].ty == locals[l as usize].ty
                        && locals[dst as usize].repr == locals[l as usize].repr)
                        .then_some(dst)
                })
                .min();
            if let Some(alias) = alias {
                for (k, v) in &mut state.reads {
                    if *v == l && !k.uses_local(alias) && compatible_cached_for(locals, alias, l, k) {
                        *v = alias;
                    }
                }
                let rebind_copies: Vec<LocalId> = state
                    .copies
                    .iter()
                    .filter_map(|(&dst, &src)| (src == l && dst != alias).then_some(dst))
                    .collect();
                for dst in rebind_copies {
                    state.copies.insert(dst, alias);
                }
                if let Some(sid) = state.str_consts.get(&l).copied() {
                    state.str_consts.entry(alias).or_insert(sid);
                }
                if let Some(sp) = state.unbox_spans.get(&l).copied() {
                    state.unbox_spans.entry(alias).or_insert(sp);
                }
            }
            state.invalidate_local(l);
            None
        }
        StmtKind::Dup(o) | StmtKind::Drop(o) => {
            invalidate_moved_operand(o, state);
            None
        }
        StmtKind::Eval(rv) => {
            if matches!(rv, RValue::Use(Operand::Const(Const::Undef))) {
                return None;
            }
            let next_req = match rv {
                RValue::Call { func, args } => req_recv_arg(func, args).map(|w| ReqRecvState {
                    witness: w,
                    req_span: stmt.span,
                    unbox_span: state.unbox_spans.get(&w).copied(),
                }),
                _ => None,
            };
            invalidate_moved_in_rvalue(rv, state);
            if rv_may_write_memory(rv, locals, purity, strings) {
                state.invalidate_memory();
            }
            state.last_req_recv = next_req;
            None
        }
        StmtKind::Assign(Place::Local(dst), rv) => {
            let dst = *dst;
            let dst_plain = plain_cse_local(locals, dst);
            let dst_slot = slot_cse_local(locals, dst);

            // Check cache hit BEFORE invalidating `dst` (RHS evaluates in pre-assignment state).
            let read_key = if dst_plain || dst_slot {
                read_key_of_rvalue(rv, state, locals, purity).filter(|k| match k {
                    ReadKey::MapSlotStr { .. } => dst_slot,
                    _ => dst_plain,
                })
            } else {
                None
            };
            let hit = read_key.as_ref().and_then(|k| {
                state
                    .reads
                    .get(k)
                    .copied()
                    .filter(|&prev| compatible_cached_for(locals, dst, prev, k))
                    .map(|prev| (prev, k.map_root()))
            });

            // Capture alias/unbox/const/move-rebind info BEFORE invalidating moved operands / `dst`.
            let str_const_val = match rv {
                RValue::Use(Operand::Const(Const::Str(sid))) => Some(*sid),
                RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                | RValue::Load(Place::Local(src)) => state.str_consts.get(src).copied(),
                _ => None,
            };
            let unbox_span_val = match rv {
                RValue::Call { func, .. } if is_view_unbox_callee(func) => Some(stmt.span),
                RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                | RValue::Load(Place::Local(src)) => state.unbox_spans.get(src).copied(),
                _ => None,
            };
            let vpr_no_write = purity.all_vt_pread_no_write
                && matches!(
                    rv,
                    RValue::Call { func, args }
                        if is_view_prop_read_bound(
                            func,
                            args,
                            Some(dst),
                            stmt.span,
                            state.last_req_recv,
                            locals,
                        )
                );
            let next_req = advance_req_recv_view_of(state.last_req_recv, dst, rv, stmt.span);
            let copy_root = if dst_plain {
                match rv {
                    RValue::Use(Operand::Copy(Place::Local(src))) | RValue::Load(Place::Local(src))
                        if *src != dst
                            && plain_base_local(locals, *src)
                            && locals[*src as usize].ty == locals[dst as usize].ty
                            && locals[*src as usize].repr == locals[dst as usize].repr =>
                    {
                        let r = state.root(*src);
                        (r != dst).then_some(r)
                    }
                    _ => None,
                }
            } else {
                None
            };
            let move_rebind: Vec<ReadKey> = if (dst_plain || dst_slot)
                && let RValue::Use(Operand::Move(Place::Local(src))) = rv
                && *src != dst
                && !locals[dst as usize].cell
                && locals[*src as usize].boxed == locals[dst as usize].boxed
                && locals[*src as usize].ty == locals[dst as usize].ty
                && locals[*src as usize].repr == locals[dst as usize].repr
            {
                state
                    .reads
                    .iter()
                    .filter(|&(k, &v)| {
                        v == *src
                            && !k.uses_local(*src)
                            && !k.uses_local(dst)
                            && compatible_cached_for(locals, dst, *src, k)
                    })
                    .map(|(k, _)| k.clone())
                    .collect()
            } else {
                Vec::new()
            };
            let unbox_info = if !locals[dst as usize].boxed && !locals[dst as usize].cell {
                if let RValue::SumGet { value: Operand::Copy(Place::Local(src)), ty, slot } = rv
                    && plain_base_local(locals, *src)
                {
                    let r = state.root(*src);
                    (r != dst).then(|| (r, ty.clone(), sum_slot_key(*slot)))
                } else {
                    None
                }
            } else {
                None
            };

            invalidate_moved_in_rvalue(rv, state);
            if hit.is_none() && !vpr_no_write && rv_may_write_memory(rv, locals, purity, strings) {
                state.invalidate_memory();
            }

            if let Some((prev, map_root)) = hit {
                if dst != prev {
                    state.invalidate_local(dst);
                    if dst_plain {
                        let r = state.root(prev);
                        if r != dst && plain_base_local(locals, r) {
                            state.copies.insert(dst, r);
                        }
                    }
                }
                state.last_req_recv = None;
                return Some((prev, map_root));
            }

            state.invalidate_local(dst);
            if let Some(sid) = str_const_val {
                state.str_consts.insert(dst, sid);
            }
            if let Some(sp) = unbox_span_val {
                state.unbox_spans.insert(dst, sp);
            }
            if let Some(r) = copy_root {
                state.copies.insert(dst, r);
            }
            if let Some(info) = unbox_info {
                state.unboxed.insert(dst, info);
            }
            for k in move_rebind {
                state.reads.insert(k, dst);
            }
            if let Some(key) = read_key
                && !key.uses_local(dst)
            {
                state.reads.insert(key, dst);
            }
            state.last_req_recv = next_req;
            None
        }
        StmtKind::Assign(place, rv) => {
            if let Place::Index { index, .. } = place {
                invalidate_moved_operand(index, state);
            }
            invalidate_moved_in_rvalue(rv, state);
            state.invalidate_memory();
            if let Place::Cell(l) = place {
                state.invalidate_local(*l);
            }
            state.last_req_recv = None;
            None
        }
    }
}

fn body_has_rc(body: &Body) -> bool {
    body.blocks
        .iter()
        .any(|blk| blk.stmts.iter().any(|st| matches!(st.kind, StmtKind::Dup(_) | StmtKind::Drop(_))))
}

fn cse_body(body: &mut Body, purity: &PurityInfo, strings: &mut Vec<String>, ptr_bytes: u64) {
    if body.small || body.blocks.is_empty() || body.blocks.len() > 4096 || body.locals.len() > 16384 {
        return;
    }
    if body_has_rc(body) {
        return;
    }

    // Fast pre-scan: skip bodies with fewer than 2 candidate pure reads.
    let mut candidates = 0usize;
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(_), rv) = &st.kind {
                match rv {
                    RValue::Load(Place::Field { .. }) => candidates += 1,
                    RValue::Call { func: Callee::Static(n), args }
                        if args.len() == 1 && purity.cse_pure_desc_get.contains(n.trim_start_matches('@')) =>
                    {
                        candidates += 1;
                    }
                    RValue::Call { func: Callee::Runtime("ts_map_slot_str"), args } if args.len() == 2 => {
                        candidates += 1;
                    }
                    RValue::Call { func, args } if is_typed_map_own_get(func, args, &body.locals) => {
                        candidates += 1;
                    }
                    _ => {}
                }
            }
        }
        match &blk.term {
            Term::Call { func: Callee::Static(n), args, dest: Some(Place::Local(_)), .. }
                if args.len() == 1 && purity.cse_pure_desc_get.contains(n.trim_start_matches('@')) =>
            {
                candidates += 1;
            }
            Term::Call { func: Callee::Runtime("ts_map_slot_str"), args, dest: Some(Place::Local(_)), .. }
                if args.len() == 2 =>
            {
                candidates += 1;
            }
            Term::Call { func, args, dest: Some(Place::Local(_)), .. }
                if is_typed_map_own_get(func, args, &body.locals) =>
            {
                candidates += 1;
            }
            _ => {}
        }
        if candidates >= 2 {
            break;
        }
    }
    if candidates < 2 {
        return;
    }

    let rpo = body.rpo();
    if rpo.is_empty() {
        return;
    }
    let nb = body.blocks.len();
    let mut preds: Vec<Vec<BlockId>> = vec![Vec::new(); nb];
    for &b in &rpo {
        for s in body.blocks[b as usize].term.successors() {
            preds[s as usize].push(b);
        }
    }
    let scopes = compute_read_scopes(body);

    // Forward intersection-meet dataflow over `rpo`.
    let mut in_states: Vec<Option<CseState>> = vec![None; nb];
    in_states[ENTRY as usize] = Some(CseState::default());
    let mut diamond_hit_record: Vec<Option<(ReadKey, LocalId)>> = vec![None; nb];
    let empty_state = CseState::default();

    let mut converged = false;
    for _ in 0..32 {
        let mut changed = false;
        diamond_hit_record.fill(None);
        for &b in &rpo {
            let Some(mut state) = in_states[b as usize].clone() else {
                continue;
            };
            let blk = &body.blocks[b as usize];
            for stmt in &blk.stmts {
                step_stmt_cse(stmt, &mut state, &body.locals, purity, strings);
            }
            if let Some((key, out)) = &diamond_hit_record[b as usize]
                && !key.uses_local(*out)
                && plain_cse_local(&body.locals, *out)
            {
                state.reads.insert(key.clone(), *out);
            }
            match &blk.term {
                Term::Goto(next) => {
                    changed |= merge_cse_state(&mut in_states[*next as usize], &state);
                }
                Term::If { cond, then, else_ } => {
                    if let Some(d) = match_iter_step_diamond(body, b, &state, &preds, &scopes, purity) {
                        let key = ReadKey::DescGet { base: d.base, func: d.getter };
                        let already_valid = state.reads.get(&key).copied().is_some_and(|prev| {
                            prev != d.out && compatible_cached_for(&body.locals, d.out, prev, &key)
                        });
                        if !already_valid {
                            diamond_hit_record[d.hit as usize] = Some((key.clone(), d.out));
                            if let Some(mr) = d.miss_ret {
                                diamond_hit_record[mr as usize] = Some((key, d.out));
                            }
                        }
                    }
                    invalidate_moved_operand(cond, &mut state);
                    state.last_req_recv = None;
                    changed |= merge_cse_state(&mut in_states[*then as usize], &state);
                    changed |= merge_cse_state(&mut in_states[*else_ as usize], &state);
                }
                Term::Switch { scrutinee, arms, default } => {
                    invalidate_moved_operand(scrutinee, &mut state);
                    state.last_req_recv = None;
                    for &(_, target) in arms {
                        changed |= merge_cse_state(&mut in_states[target as usize], &state);
                    }
                    changed |= merge_cse_state(&mut in_states[*default as usize], &state);
                }
                Term::Call { func, args, dest, ret, unwind } => {
                    if let Some(u) = unwind {
                        changed |= merge_cse_state(&mut in_states[*u as usize], &empty_state);
                    }
                    let dest_local = match dest {
                        Some(Place::Local(d)) => Some(*d),
                        _ => None,
                    };
                    let vpr_no_write = purity.all_vt_pread_no_write
                        && is_view_prop_read_bound(
                            func,
                            args,
                            dest_local,
                            blk.span,
                            state.last_req_recv,
                            &body.locals,
                        );
                    let next_req = if dest.is_none() {
                        req_recv_arg(func, args).map(|w| ReqRecvState {
                            witness: w,
                            req_span: blk.span,
                            unbox_span: state.unbox_spans.get(&w).copied(),
                        })
                    } else {
                        None
                    };
                    let next_unbox = (dest_local.is_some() && is_view_unbox_callee(func)).then_some(blk.span);
                    let term_key = match dest {
                        Some(Place::Local(dst)) => {
                            let dst = *dst;
                            let dst_plain = plain_cse_local(&body.locals, dst);
                            let dst_slot = slot_cse_local(&body.locals, dst);
                            if dst_plain || dst_slot {
                                read_key_of_call(func, args, &state, &body.locals, purity)
                                    .filter(|k| match k {
                                        ReadKey::MapSlotStr { .. } => dst_slot,
                                        _ => dst_plain,
                                    })
                                    .map(|k| (dst, k))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    let hit = term_key.as_ref().and_then(|(dst, k)| {
                        state
                            .reads
                            .get(k)
                            .copied()
                            .filter(|&prev| compatible_cached_for(&body.locals, *dst, prev, k))
                    });
                    for a in args {
                        invalidate_moved_operand(a, &mut state);
                    }
                    if let Callee::Virtual { recv, .. }
                    | Callee::Closure(recv)
                    | Callee::Foreign { ptr: recv, .. }
                    | Callee::Bound { witness: recv, .. }
                    | Callee::Lambda { closure: recv, .. } = func
                    {
                        invalidate_moved_operand(recv, &mut state);
                    }
                    if hit.is_none()
                        && !vpr_no_write
                        && !callee_is_no_write(func, args, &body.locals, purity, strings)
                    {
                        state.invalidate_memory();
                    }
                    match dest {
                        Some(Place::Local(dst)) => {
                            let dst = *dst;
                            if let Some(prev) = hit {
                                if dst != prev {
                                    state.invalidate_local(dst);
                                    if plain_cse_local(&body.locals, dst) {
                                        let r = state.root(prev);
                                        if r != dst && plain_base_local(&body.locals, r) {
                                            state.copies.insert(dst, r);
                                        }
                                    }
                                }
                            } else {
                                state.invalidate_local(dst);
                                if let Some(sp) = next_unbox {
                                    state.unbox_spans.insert(dst, sp);
                                }
                                if let Some((_, key)) = term_key
                                    && !key.uses_local(dst)
                                {
                                    state.reads.insert(key, dst);
                                }
                            }
                        }
                        Some(Place::Field { .. } | Place::Index { .. } | Place::Global(_)) => {
                            state.invalidate_memory();
                        }
                        Some(Place::Cell(l)) => {
                            state.invalidate_memory();
                            state.invalidate_local(*l);
                        }
                        None => {}
                    }
                    state.last_req_recv = next_req;
                    changed |= merge_cse_state(&mut in_states[*ret as usize], &state);
                }
                Term::Await { ret, unwind, .. } => {
                    changed |= merge_cse_state(&mut in_states[*ret as usize], &empty_state);
                    if let Some(u) = unwind {
                        changed |= merge_cse_state(&mut in_states[*u as usize], &empty_state);
                    }
                }
                Term::Yield { ret, .. } => {
                    changed |= merge_cse_state(&mut in_states[*ret as usize], &empty_state);
                }
                Term::Throw { unwind: Some(u), .. } => {
                    changed |= merge_cse_state(&mut in_states[*u as usize], &empty_state);
                }
                Term::Return(_) | Term::Throw { unwind: None, .. } | Term::Resume | Term::Park | Term::Unreachable => {}
            }
        }
        if !changed {
            converged = true;
            break;
        }
    }
    if !converged {
        return;
    }

    // Single rewrite pass using the converged `in_states`.
    let mut skipped = vec![false; nb];
    let mut changed = false;
    let mut pruned = false;

    for &b in &rpo {
        if skipped[b as usize] {
            continue;
        }
        let Some(mut state) = in_states[b as usize].clone() else {
            continue;
        };

        // Check `IterFastDiamond` before mutating statements of `b`.
        let stmts_len = body.blocks[b as usize].stmts.len();
        let mut new_stmts = Vec::with_capacity(stmts_len + 1);
        let old_stmts = std::mem::take(&mut body.blocks[b as usize].stmts);
        for mut stmt in old_stmts {
            if let Some((prev, map_root)) = step_stmt_cse(&stmt, &mut state, &body.locals, purity, strings) {
                changed = true;
                if let StmtKind::Assign(Place::Local(dst), rv) = &mut stmt.kind {
                    if *dst == prev {
                        continue;
                    }
                    if let Some(mroot) = map_root
                        && body.locals[*dst as usize].boxed
                        && body.locals[*dst as usize].borrows.is_some()
                    {
                        body.locals[*dst as usize].borrows = Some(mroot);
                    }
                    *rv = RValue::Use(Operand::Copy(Place::Local(prev)));
                }
            }
            new_stmts.push(stmt);
        }
        body.blocks[b as usize].stmts = new_stmts;

        // Check `iter_step_fast` diamond rewrite at terminator.
        let diamond_hit = match_iter_step_diamond(body, b, &state, &preds, &scopes, purity).and_then(|d| {
            let key = ReadKey::DescGet { base: d.base, func: d.getter.clone() };
            let prev = state
                .reads
                .get(&key)
                .copied()
                .filter(|&p| compatible_cached_for(&body.locals, d.out, p, &key))?;
            Some((d, prev))
        });
        if let Some((d, prev)) = diamond_hit {
            let span = body.blocks[b as usize].span;
            if d.out != prev {
                body.blocks[b as usize].stmts.push(Stmt::new(
                    StmtKind::Assign(Place::Local(d.out), RValue::Use(Operand::Copy(Place::Local(prev)))),
                    span,
                ));
            }
            body.blocks[b as usize].term = Term::Goto(d.join);
            skipped[d.hit as usize] = true;
            skipped[d.miss as usize] = true;
            if let Some(mr) = d.miss_ret {
                skipped[mr as usize] = true;
            }
            changed = true;
            pruned = true;
            continue;
        }

        // Check `Term::Call` rewrite for pure `ts.desc.get.*` and `ts_map_slot_str`.
        let term_hit = match &body.blocks[b as usize].term {
            Term::Call { func, args, dest: Some(Place::Local(dst)), ret, .. } => {
                let dst = *dst;
                let dst_plain = plain_cse_local(&body.locals, dst);
                let dst_slot = slot_cse_local(&body.locals, dst);
                if dst_plain || dst_slot {
                    read_key_of_call(func, args, &state, &body.locals, purity)
                        .filter(|k| match k {
                            ReadKey::MapSlotStr { .. } => dst_slot,
                            _ => dst_plain,
                        })
                        .and_then(|key| {
                            let prev = state
                                .reads
                                .get(&key)
                                .copied()
                                .filter(|&prev| compatible_cached_for(&body.locals, dst, prev, &key))?;
                            Some((dst, prev, *ret, key.map_root()))
                        })
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some((dst, prev, ret, map_root)) = term_hit {
            let span = body.blocks[b as usize].span;
            if dst != prev {
                if let Some(mroot) = map_root
                    && body.locals[dst as usize].boxed
                    && body.locals[dst as usize].borrows.is_some()
                {
                    body.locals[dst as usize].borrows = Some(mroot);
                }
                body.blocks[b as usize].stmts.push(Stmt::new(
                    StmtKind::Assign(Place::Local(dst), RValue::Use(Operand::Copy(Place::Local(prev)))),
                    span,
                ));
            }
            body.blocks[b as usize].term = Term::Goto(ret);
            changed = true;
            pruned = true;
        }
    }

    if pruned {
        crate::mir::clear_unreachable(body);
    }
    if changed {
        run(body, strings, ptr_bytes);
    }
}

fn cse_pure_reads(bodies: &mut [Body], strings: &mut Vec<String>, ptr_bytes: u64) {
    if bodies.is_empty() {
        return;
    }
    let purity = compute_purity(bodies, strings);
    for body in bodies.iter_mut() {
        cse_body(body, &purity, strings, ptr_bytes);
    }
}

// ---------------------------------------------------------------------------
// Provably JS-semantics-safe zero-capture `ClosureKind::Fresh -> Static`
// ---------------------------------------------------------------------------

/// Checks whether local `target` (and any plain copy locals derived from it) is
/// used ONLY as the callee of `Callee::Closure` / `Callee::Lambda`, or passed as
/// a `call_only_params`-verified parameter to `Callee::Static` (plus RC/storage
/// markers). Never compared, stored, returned, boxed, or passed to opaque code.
fn local_is_strictly_call_only(
    body: &Body,
    target: LocalId,
    name_to_idx: &HashMap<&str, usize>,
    call_only_params: &[Vec<bool>],
) -> bool {
    let locals = &body.locals;
    if locals[target as usize].boxed || locals[target as usize].cell {
        return false;
    }
    // Count writes per local to ensure copy aliases are single-def.
    let mut def_count = vec![0u32; locals.len()];
    for &p in &body.params {
        def_count[p as usize] = 1;
    }
    for blk in &body.blocks {
        for stmt in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &stmt.kind {
                def_count[*l as usize] = def_count[*l as usize].saturating_add(1);
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            def_count[l as usize] = def_count[l as usize].saturating_add(1);
        }
    }
    if def_count[target as usize] != 1 {
        return false;
    }

    // Transitively collect single-def plain copy locals derived from `target`.
    let mut tracked: HashSet<LocalId> = HashSet::default();
    tracked.insert(target);
    loop {
        let mut grew = false;
        for blk in &body.blocks {
            for stmt in &blk.stmts {
                if let StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                    | RValue::Load(Place::Local(src)),
                ) = &stmt.kind
                    && tracked.contains(src)
                    && !tracked.contains(dst)
                {
                    if def_count[*dst as usize] != 1
                        || locals[*dst as usize].boxed
                        || locals[*dst as usize].cell
                    {
                        return false;
                    }
                    tracked.insert(*dst);
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }

    let mentions_tracked_op = |o: &Operand| o.local().is_some_and(|l| tracked.contains(&l));

    let check_call = |func: &Callee, args: &[Operand]| -> bool {
        let callee_ok = match func {
            Callee::Closure(_) | Callee::Lambda { .. } => true,
            Callee::Virtual { recv, .. } | Callee::Bound { witness: recv, .. } | Callee::Foreign { ptr: recv, .. } => {
                !mentions_tracked_op(recv)
            }
            Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => true,
        };
        if !callee_ok {
            return false;
        }
        for (idx, arg) in args.iter().enumerate() {
            if !mentions_tracked_op(arg) {
                continue;
            }
            let Callee::Static(name) = func else {
                return false;
            };
            let Some(&ci) = name_to_idx.get(name.trim_start_matches('@')) else {
                return false;
            };
            if !call_only_params[ci].get(idx).copied().unwrap_or(false) {
                return false;
            }
        }
        true
    };

    for blk in &body.blocks {
        for stmt in &blk.stmts {
            match &stmt.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) | StmtKind::Dup(_) | StmtKind::Drop(_) => {}
                StmtKind::Assign(place, rv) => {
                    match place {
                        Place::Local(_) => {}
                        Place::Field { base, .. } | Place::Cell(base) => {
                            if tracked.contains(base) {
                                return false;
                            }
                        }
                        Place::Index { base, index } => {
                            if tracked.contains(base) || mentions_tracked_op(index) {
                                return false;
                            }
                        }
                        Place::Global(_) => {}
                    }
                    match rv {
                        RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                        | RValue::Load(Place::Local(src))
                            if tracked.contains(src) =>
                        {
                            // Already checked: must assign to a tracked plain local.
                            let Place::Local(dst) = place else {
                                return false;
                            };
                            if !tracked.contains(dst) {
                                return false;
                            }
                        }
                        RValue::Call { func, args } => {
                            if !check_call(func, args) {
                                return false;
                            }
                        }
                        _ => {
                            let mut bad = false;
                            crate::mir::rvalue_reads(rv, &mut |o| {
                                if mentions_tracked_op(o) {
                                    bad = true;
                                }
                            });
                            if bad {
                                return false;
                            }
                        }
                    }
                }
                StmtKind::Eval(RValue::Call { func, args }) => {
                    if !check_call(func, args) {
                        return false;
                    }
                }
                StmtKind::Eval(rv) => {
                    let mut bad = false;
                    crate::mir::rvalue_reads(rv, &mut |o| {
                        if mentions_tracked_op(o) {
                            bad = true;
                        }
                    });
                    if bad {
                        return false;
                    }
                }
            }
        }
        match &blk.term {
            Term::Call { func, args, dest, .. } => {
                if let Some(Place::Field { base, .. } | Place::Cell(base)) = dest
                    && tracked.contains(base)
                {
                    return false;
                }
                if let Some(Place::Index { base, index }) = dest
                    && (tracked.contains(base) || mentions_tracked_op(index))
                {
                    return false;
                }
                if !check_call(func, args) {
                    return false;
                }
            }
            other => {
                if crate::mir::terminator_reads(other).iter().any(|l| tracked.contains(l)) {
                    return false;
                }
            }
        }
    }
    true
}

/// Promotes zero-capture `ClosureKind::Fresh` closures to `ClosureKind::Static`
/// ONLY when JS `===` function identity and per-instance property mutability are
/// provably unobservable:
/// 1. Non-loop block of a once-per-thread top-level init body (`is_entry`,
///    `is_worker && !is_teardown`, or a once-per-thread `is_module_init`), with
///    a globally unique closure target symbol `func`.
/// 2. Any zero-capture non-constructor (`Arrow`/`NonConstructor`) closure with a
///    globally unique `func` whose local is strictly call-only (never compared,
///    stored, returned, boxed, or passed to opaque code).
fn promote_static_closures(bodies: &mut [Body]) {
    let mut closure_sites: HashMap<String, usize> = HashMap::default();
    let mut has_fresh_zero = false;
    for body in bodies.iter() {
        for blk in &body.blocks {
            for stmt in &blk.stmts {
                if let StmtKind::Assign(_, RValue::Closure { func, env, kind, .. })
                | StmtKind::Eval(RValue::Closure { func, env, kind, .. }) = &stmt.kind
                {
                    let bare = func.trim_start_matches('@');
                    *closure_sites.entry(bare.to_string()).or_default() += 1;
                    if *kind == ClosureKind::Fresh && env.is_empty() {
                        has_fresh_zero = true;
                    }
                }
            }
        }
    }
    if !has_fresh_zero {
        return;
    }

    let name_to_idx: HashMap<&str, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@'), i))
        .collect();

    // Verify which `is_module_init` bodies are called at most once per entry/worker
    // and never from inside a loop or other body.
    let mut safe_module_init: Vec<bool> = bodies.iter().map(|b| b.is_module_init).collect();
    for body in bodies.iter() {
        let caller_once = (body.is_entry || (body.is_worker && !body.is_teardown))
            && !body.is_async
            && !body.is_generator
            && body.coroutine.is_none();
        let cycles = crate::mir::blocks_on_a_cycle(body);
        let mut called_here: HashSet<usize> = HashSet::default();
        for (bidx, blk) in body.blocks.iter().enumerate() {
            let in_cycle = cycles.contains(&(bidx as BlockId));
            let mut note_callee = |func: &Callee| {
                if let Callee::Static(name) = func
                    && let Some(&ci) = name_to_idx.get(name.trim_start_matches('@'))
                    && bodies[ci].is_module_init
                    && (!caller_once || in_cycle || !called_here.insert(ci))
                {
                    safe_module_init[ci] = false;
                }
            };
            for stmt in &blk.stmts {
                if let StmtKind::Assign(_, RValue::Call { func, .. })
                | StmtKind::Eval(RValue::Call { func, .. }) = &stmt.kind
                {
                    note_callee(func);
                }
            }
            if let Term::Call { func, .. } = &blk.term {
                note_callee(func);
            }
        }
    }

    // Bottom-up fixed point for strictly call-only parameters (for Case 2).
    let mut call_only_params: Vec<Vec<bool>> = bodies
        .iter()
        .map(|b| vec![false; b.params.len()])
        .collect();
    for _ in 0..8 {
        let mut changed = false;
        for (bi, body) in bodies.iter().enumerate() {
            if body.small || body.blocks.len() > 2048 {
                continue;
            }
            for (pi, &param) in body.params.iter().enumerate() {
                if call_only_params[bi][pi] {
                    continue;
                }
                if !matches!(body.locals[param as usize].ty.inner(), Ty::Fn(_)) {
                    continue;
                }
                if local_is_strictly_call_only(body, param, &name_to_idx, &call_only_params) {
                    call_only_params[bi][pi] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Decide promotions per body (read-only analysis pass, then mutate).
    let mut to_promote: Vec<(usize, usize, usize)> = Vec::new();
    for (bi, body) in bodies.iter().enumerate() {
        let once_body = ((body.is_entry || (body.is_worker && !body.is_teardown))
            && !body.is_async
            && !body.is_generator
            && body.coroutine.is_none())
            || (safe_module_init[bi]
                && !body.is_async
                && !body.is_generator
                && body.coroutine.is_none());
        let cycles = if once_body {
            crate::mir::blocks_on_a_cycle(body)
        } else {
            HashSet::default()
        };

        for (bidx, blk) in body.blocks.iter().enumerate() {
            let in_cycle = cycles.contains(&(bidx as BlockId));
            for (si, stmt) in blk.stmts.iter().enumerate() {
                let (dst_local, func, env, kind, fn_kind) = match &stmt.kind {
                    StmtKind::Assign(
                        Place::Local(l),
                        RValue::Closure { func, env, kind, function_kind, .. },
                    ) => (Some(*l), func, env, *kind, *function_kind),
                    StmtKind::Assign(_, RValue::Closure { func, env, kind, function_kind, .. }) => {
                        (None, func, env, *kind, *function_kind)
                    }
                    _ => continue,
                };
                if kind != ClosureKind::Fresh || !env.is_empty() {
                    continue;
                }
                let bare = func.trim_start_matches('@');
                if closure_sites.get(bare).copied() != Some(1) {
                    continue;
                }
                let case1 = once_body && !in_cycle;
                let case2 = !case1
                    && matches!(
                        fn_kind,
                        crate::ty::FunctionKind::Arrow | crate::ty::FunctionKind::NonConstructor
                    )
                    && dst_local.is_some_and(|l| {
                        local_is_strictly_call_only(body, l, &name_to_idx, &call_only_params)
                    });
                if case1 || case2 {
                    to_promote.push((bi, bidx, si));
                }
            }
        }
    }

    for (bi, bidx, si) in to_promote {
        if let StmtKind::Assign(_, RValue::Closure { kind, .. }) =
            &mut bodies[bi].blocks[bidx].stmts[si].kind
        {
            *kind = ClosureKind::Static;
        }
    }
}

#[cfg(test)]
mod cse_and_closure_tests {
    use super::*;
    use crate::ty::{FnTy, FunctionKind, Repr, SumSlot, Ty};

    fn make_pure_desc_get(name: &str, shape_id: u32, field_idx: u32) -> Body {
        let mut b = Body::new(name.into(), (Ty::Unknown, Repr::F64));
        let subj = b.new_local(Ty::Unknown, Repr::F64, Some("subj".into()));
        b.params.push(subj);
        let raw = b.new_temp(Ty::Shape(shape_id), Repr::F64);
        let out = b.new_temp(Ty::Unknown, Repr::F64);
        let bb = b.new_block();
        b.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(raw),
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(subj)),
                    ty: Ty::Shape(shape_id),
                    slot: SumSlot::Desc,
                },
            ),
            oxc_span::Span::default(),
        ));
        b.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out),
                RValue::Load(Place::Field {
                    base: raw,
                    index: field_idx,
                    owner: FieldOwner::Shape(shape_id),
                }),
            ),
            oxc_span::Span::default(),
        ));
        b.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));
        b
    }

    fn make_pure_unbox_slot(name: &str) -> Body {
        let mut b = Body::new(name.into(), (Ty::Bool, Repr::Int));
        let inp = b.new_local(Ty::Unknown, Repr::F64, Some("u".into()));
        b.params.push(inp);
        let tag = b.new_temp(Ty::Num, Repr::Int);
        let res = b.new_temp(Ty::Bool, Repr::Int);
        let bb = b.new_block();
        b.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(tag), RValue::SumTag(Operand::Copy(Place::Local(inp)))),
            oxc_span::Span::default(),
        ));
        b.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(res),
                RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(tag)), Operand::Const(Const::Int(6))),
            ),
            oxc_span::Span::default(),
        ));
        b.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));
        b
    }

    fn count_calls_to(body: &Body, target: &str) -> usize {
        let mut n = 0;
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(_, RValue::Call { func: Callee::Static(f), .. })
                | StmtKind::Eval(RValue::Call { func: Callee::Static(f), .. }) = &st.kind
                    && f.trim_start_matches('@') == target
                {
                    n += 1;
                }
            }
            if let Term::Call { func: Callee::Static(f), .. } = &blk.term
                && f.trim_start_matches('@') == target
            {
                n += 1;
            }
        }
        n
    }

    #[test]
    fn cse_dominating_pure_desc_get_across_branches_and_unbox_view() {
        let desc_get = make_pure_desc_get("ts.desc.get.0", 1, 1);
        let unbox_slot = make_pure_unbox_slot("ts.unbox.view.7.slot.0");

        let mut caller = Body::new("gen_driver".into(), (Ty::Unknown, Repr::F64));
        let result = caller.new_local(Ty::Unknown, Repr::F64, Some("result".into()));
        caller.params.push(result);
        let v1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let is_exit = caller.new_temp(Ty::Bool, Repr::Int);
        let v2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let v3 = caller.new_temp(Ty::Unknown, Repr::F64);

        let b0 = caller.new_block();
        let b_exit = caller.new_block();
        let b_after_v2 = caller.new_block();
        let b_else = caller.new_block();
        let b_pad = caller.new_block();

        // b0: v1 = ts.desc.get.0(result); is_exit = ts.unbox.view.7.slot.0(v1); if is_exit -> b_exit else b_else
        caller.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(v1),
                RValue::Call {
                    func: Callee::Static("ts.desc.get.0".into()),
                    args: vec![Operand::Copy(Place::Local(result))],
                },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_exit),
                RValue::Call {
                    func: Callee::Static("ts.unbox.view.7.slot.0".into()),
                    args: vec![Operand::Copy(Place::Local(v1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(is_exit)),
            then: b_exit,
            else_: b_else,
        };

        // b_exit: Term::Call v2 = ts.desc.get.0(result) -> ret b_after_v2, unwind b_pad
        caller.blocks[b_exit as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.0".into()),
            args: vec![Operand::Copy(Place::Local(result))],
            dest: Some(Place::Local(v2)),
            ret: b_after_v2,
            unwind: Some(b_pad),
        };
        caller.blocks[b_pad as usize].term = Term::Resume;

        // b_after_v2: v3 = ts.desc.get.0(result); return v3
        caller.blocks[b_after_v2 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(v3),
                RValue::Call {
                    func: Callee::Static("ts.desc.get.0".into()),
                    args: vec![Operand::Copy(Place::Local(result))],
                },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_after_v2 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(v3))));
        caller.blocks[b_else as usize].term = Term::Return(Some(Operand::Copy(Place::Local(v1))));

        let mut bodies = vec![desc_get, unbox_slot, caller];
        let mut strings = Vec::new();
        globals(&mut bodies, &mut strings, 8);

        let caller = &bodies[2];
        assert_eq!(count_calls_to(caller, "ts.desc.get.0"), 1);
        assert!(matches!(caller.blocks[b_exit as usize].term, Term::Goto(t) if t == b_after_v2));
        assert!(matches!(caller.blocks[b_pad as usize].term, Term::Unreachable));
        assert!(crate::verify::verify(caller).is_ok());
    }

    #[test]
    fn cse_iter_step_fast_diamond_across_pure_check() {
        let desc_get = make_pure_desc_get("ts.desc.get.0", 5, 1);
        let unbox_slot = make_pure_unbox_slot("ts.unbox.view.7.slot.0");

        let mut caller = Body::new("iter_loop_body".into(), (Ty::Unknown, Repr::F64));
        let state = caller.new_local(Ty::Unknown, Repr::F64, Some("state".into()));
        caller.params.push(state);
        let is1 = caller.new_temp(Ty::Bool, Repr::Int);
        let raw1 = caller.new_temp(Ty::Shape(5), Repr::F64);
        let out1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let is_exit = caller.new_temp(Ty::Bool, Repr::Int);
        let is2 = caller.new_temp(Ty::Bool, Repr::Int);
        let raw2 = caller.new_temp(Ty::Shape(5), Repr::F64);
        let out2 = caller.new_temp(Ty::Unknown, Repr::F64);

        let b_chk1 = caller.new_block();
        let b_hit1 = caller.new_block();
        let b_miss1 = caller.new_block();
        let b_join1 = caller.new_block();
        let b_hit2 = caller.new_block();
        let b_miss2 = caller.new_block();
        let b_join2 = caller.new_block();

        // Diamond 1
        caller.blocks[b_chk1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is1),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(state)),
                    ask: DescAsk::Exact(Ty::Shape(5)),
                    tag: 6,
                },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_chk1 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is1)), then: b_hit1, else_: b_miss1 };
        caller.blocks[b_hit1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(raw1),
                RValue::SumGet { value: Operand::Copy(Place::Local(state)), ty: Ty::Shape(5), slot: SumSlot::Desc },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_hit1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out1),
                RValue::Load(Place::Field { base: raw1, index: 1, owner: FieldOwner::Shape(5) }),
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_hit1 as usize].term = Term::Goto(b_join1);
        caller.blocks[b_miss1 as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.0".into()),
            args: vec![Operand::Copy(Place::Local(state))],
            dest: Some(Place::Local(out1)),
            ret: b_join1,
            unwind: None,
        };

        // Intervening pure call + Diamond 2
        caller.blocks[b_join1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_exit),
                RValue::Call {
                    func: Callee::Static("ts.unbox.view.7.slot.0".into()),
                    args: vec![Operand::Copy(Place::Local(out1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_join1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is2),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(state)),
                    ask: DescAsk::Exact(Ty::Shape(5)),
                    tag: 6,
                },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_join1 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is2)), then: b_hit2, else_: b_miss2 };
        caller.blocks[b_hit2 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(raw2),
                RValue::SumGet { value: Operand::Copy(Place::Local(state)), ty: Ty::Shape(5), slot: SumSlot::Desc },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_hit2 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out2),
                RValue::Load(Place::Field { base: raw2, index: 1, owner: FieldOwner::Shape(5) }),
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_hit2 as usize].term = Term::Goto(b_join2);
        caller.blocks[b_miss2 as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.0".into()),
            args: vec![Operand::Copy(Place::Local(state))],
            dest: Some(Place::Local(out2)),
            ret: b_join2,
            unwind: None,
        };
        caller.blocks[b_join2 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out2))));

        let mut bodies = vec![desc_get, unbox_slot, caller];
        let mut strings = Vec::new();
        globals(&mut bodies, &mut strings, 8);

        let caller = &bodies[2];
        assert_eq!(count_calls_to(caller, "ts.desc.get.0"), 1);
        assert!(matches!(caller.blocks[b_join1 as usize].term, Term::Goto(t) if t == b_join2));
        assert!(matches!(caller.blocks[b_hit2 as usize].term, Term::Unreachable));
        assert!(matches!(caller.blocks[b_miss2 as usize].term, Term::Unreachable));
        assert!(crate::verify::verify(caller).is_ok());
    }

    #[test]
    fn cse_invalidates_on_heap_store_reassign_impure_call_and_conditional_write() {
        // 1. Heap store between two `ts.desc.get.0(result)` calls must prevent CSE.
        let desc_get = make_pure_desc_get("ts.desc.get.0", 1, 0);
        let mut b_store = Body::new("with_store".into(), (Ty::Unknown, Repr::F64));
        let res = b_store.new_local(Ty::Unknown, Repr::F64, None);
        let obj = b_store.new_local(Ty::Shape(1), Repr::F64, None);
        b_store.params.extend([res, obj]);
        let v1 = b_store.new_temp(Ty::Unknown, Repr::F64);
        let v2 = b_store.new_temp(Ty::Unknown, Repr::F64);
        let bb = b_store.new_block();
        b_store.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(v1),
                RValue::Call {
                    func: Callee::Static("ts.desc.get.0".into()),
                    args: vec![Operand::Copy(Place::Local(res))],
                },
            ),
            oxc_span::Span::default(),
        ));
        b_store.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Field { base: obj, index: 0, owner: FieldOwner::Shape(1) },
                RValue::Use(Operand::Copy(Place::Local(v1))),
            ),
            oxc_span::Span::default(),
        ));
        b_store.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(v2),
                RValue::Call {
                    func: Callee::Static("ts.desc.get.0".into()),
                    args: vec![Operand::Copy(Place::Local(res))],
                },
            ),
            oxc_span::Span::default(),
        ));
        b_store.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(v2))));

        // 2. Local reassignment between two reads must prevent CSE.
        let mut b_reassign = Body::new("with_reassign".into(), (Ty::Unknown, Repr::F64));
        let r1 = b_reassign.new_local(Ty::Unknown, Repr::F64, None);
        let r2 = b_reassign.new_local(Ty::Unknown, Repr::F64, None);
        b_reassign.params.extend([r1, r2]);
        let a1 = b_reassign.new_temp(Ty::Unknown, Repr::F64);
        let a2 = b_reassign.new_temp(Ty::Unknown, Repr::F64);
        let bb = b_reassign.new_block();
        b_reassign.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(a1),
                RValue::Call {
                    func: Callee::Static("ts.desc.get.0".into()),
                    args: vec![Operand::Copy(Place::Local(r1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        b_reassign.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(r1), RValue::Use(Operand::Copy(Place::Local(r2)))),
            oxc_span::Span::default(),
        ));
        b_reassign.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(a2),
                RValue::Call {
                    func: Callee::Static("ts.desc.get.0".into()),
                    args: vec![Operand::Copy(Place::Local(r1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        b_reassign.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(a2))));

        // 3. Conditional heap store on one arm of a diamond must prevent CSE after the merge.
        let mut impure_fn = Body::new("mutator".into(), (Ty::Void, Repr::Int));
        let mb = impure_fn.new_block();
        impure_fn.blocks[mb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Global("g.counter".into()), RValue::Use(Operand::Const(Const::Int(1)))),
            oxc_span::Span::default(),
        ));
        impure_fn.blocks[mb as usize].term = Term::Return(None);

        let mut b_diamond = Body::new("cond_mutate".into(), (Ty::Unknown, Repr::F64));
        let d_res = b_diamond.new_local(Ty::Unknown, Repr::F64, None);
        let d_cond = b_diamond.new_local(Ty::Bool, Repr::Int, None);
        b_diamond.params.extend([d_res, d_cond]);
        let dv1 = b_diamond.new_temp(Ty::Unknown, Repr::F64);
        let dv2 = b_diamond.new_temp(Ty::Unknown, Repr::F64);
        let d0 = b_diamond.new_block();
        let d_mut = b_diamond.new_block();
        let d_clean = b_diamond.new_block();
        let d_join = b_diamond.new_block();
        b_diamond.blocks[d0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(dv1),
                RValue::Call {
                    func: Callee::Static("ts.desc.get.0".into()),
                    args: vec![Operand::Copy(Place::Local(d_res))],
                },
            ),
            oxc_span::Span::default(),
        ));
        b_diamond.blocks[d0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(d_cond)), then: d_mut, else_: d_clean };
        b_diamond.blocks[d_mut as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call { func: Callee::Static("mutator".into()), args: Vec::new() }),
            oxc_span::Span::default(),
        ));
        b_diamond.blocks[d_mut as usize].term = Term::Goto(d_join);
        b_diamond.blocks[d_clean as usize].term = Term::Goto(d_join);
        b_diamond.blocks[d_join as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(dv2),
                RValue::Call {
                    func: Callee::Static("ts.desc.get.0".into()),
                    args: vec![Operand::Copy(Place::Local(d_res))],
                },
            ),
            oxc_span::Span::default(),
        ));
        b_diamond.blocks[d_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(dv2))));

        let mut bodies = vec![desc_get, impure_fn, b_store, b_reassign, b_diamond];
        let mut strings = Vec::new();
        globals(&mut bodies, &mut strings, 8);

        assert_eq!(count_calls_to(&bodies[2], "ts.desc.get.0"), 2);
        assert_eq!(count_calls_to(&bodies[3], "ts.desc.get.0"), 2);
        assert_eq!(count_calls_to(&bodies[4], "ts.desc.get.0"), 2);
        for b in &bodies[2..] {
            assert!(crate::verify::verify(b).is_ok());
        }
    }

    #[test]
    fn cse_rejects_impure_desc_get_and_fresh_alloc_getter() {
        // Impure `ts.desc.get.1` calling a user getter closure.
        let mut impure_desc = Body::new("ts.desc.get.1".into(), (Ty::Unknown, Repr::F64));
        let subj = impure_desc.new_local(Ty::Unknown, Repr::F64, None);
        impure_desc.params.push(subj);
        let clo = impure_desc.new_temp(Ty::Fn(std::sync::Arc::new(FnTy::any_fn())), Repr::F64);
        let out = impure_desc.new_temp(Ty::Unknown, Repr::F64);
        let bb = impure_desc.new_block();
        impure_desc.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(out),
                RValue::Call {
                    func: Callee::Closure(Operand::Copy(Place::Local(clo))),
                    args: vec![Operand::Const(Const::Int(0))],
                },
            ),
            oxc_span::Span::default(),
        ));
        impure_desc.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        // Pure-but-allocating `ts.desc.get.2` (`get x() { return {}; }`): must NOT CSE.
        let mut fresh_getter = Body::new("get_fresh_obj".into(), (Ty::Shape(9), Repr::F64));
        let fg_out = fresh_getter.new_temp(Ty::Shape(9), Repr::F64);
        let fg_bb = fresh_getter.new_block();
        fresh_getter.blocks[fg_bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(fg_out),
                RValue::Object { shape: 9, fields: Vec::new(), on_stack: false, present: Presence::all(), spread: Vec::new() },
            ),
            oxc_span::Span::default(),
        ));
        fresh_getter.blocks[fg_bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(fg_out))));

        let mut alloc_desc = Body::new("ts.desc.get.2".into(), (Ty::Unknown, Repr::F64));
        let a_subj = alloc_desc.new_local(Ty::Unknown, Repr::F64, None);
        alloc_desc.params.push(a_subj);
        let a_tmp = alloc_desc.new_temp(Ty::Shape(9), Repr::F64);
        let a_out = alloc_desc.new_temp(Ty::Unknown, Repr::F64);
        let a_bb = alloc_desc.new_block();
        alloc_desc.blocks[a_bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(a_tmp),
                RValue::Call { func: Callee::Static("get_fresh_obj".into()), args: Vec::new() },
            ),
            oxc_span::Span::default(),
        ));
        alloc_desc.blocks[a_bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(a_out),
                RValue::SumNew {
                    tag: 6,
                    slot: SumSlot::Desc,
                    value: Operand::Copy(Place::Local(a_tmp)),
                    desc: Some(Ty::Shape(9)),
                    on_stack: false,
                },
            ),
            oxc_span::Span::default(),
        ));
        alloc_desc.blocks[a_bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(a_out))));

        let mut caller = Body::new("test_reject".into(), (Ty::Unknown, Repr::F64));
        let x = caller.new_local(Ty::Unknown, Repr::F64, None);
        caller.params.push(x);
        let p1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let p2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let q1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let q2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let cb = caller.new_block();
        for (dst, callee) in [
            (p1, "ts.desc.get.1"),
            (p2, "ts.desc.get.1"),
            (q1, "ts.desc.get.2"),
            (q2, "ts.desc.get.2"),
        ] {
            caller.blocks[cb as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Call {
                        func: Callee::Static(callee.into()),
                        args: vec![Operand::Copy(Place::Local(x))],
                    },
                ),
                oxc_span::Span::default(),
            ));
        }
        caller.blocks[cb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(q2))));

        let mut bodies = vec![impure_desc, fresh_getter, alloc_desc, caller];
        let mut strings = Vec::new();
        globals(&mut bodies, &mut strings, 8);

        assert_eq!(count_calls_to(&bodies[3], "ts.desc.get.1"), 2);
        assert_eq!(count_calls_to(&bodies[3], "ts.desc.get.2"), 2);
        assert!(crate::verify::verify(&bodies[3]).is_ok());
    }

    #[test]
    fn promotes_safe_zero_capture_closures_without_breaking_identity() {
        let fn_ty = Ty::Fn(std::sync::Arc::new(FnTy::any_fn()));

        // Entry body:
        // - `c_once` in non-loop block -> promoted to `Static`.
        // - `c_loop_eq` in loop block compared via `BinOp::Eq` -> stays `Fresh`.
        // - `c_loop_call` in loop block, strictly call-only `Arrow` -> promoted to `Static`.
        let mut entry = Body::new("main".into(), (Ty::Void, Repr::Int));
        entry.is_entry = true;
        let c_once = entry.new_temp(fn_ty.clone(), Repr::F64);
        let c_loop_eq = entry.new_temp(fn_ty.clone(), Repr::F64);
        let c_prev = entry.new_local(fn_ty.clone(), Repr::F64, None);
        let c_loop_call = entry.new_temp(fn_ty, Repr::F64);
        let eq = entry.new_temp(Ty::Bool, Repr::Int);

        let b0 = entry.new_block();
        let b_loop = entry.new_block();
        let b_exit = entry.new_block();

        entry.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(c_once),
                RValue::Closure {
                    func: "lam.once".into(),
                    env: Vec::new(),
                    env_shape: 0,
                    kind: ClosureKind::Fresh,
                    function_kind: FunctionKind::Arrow,
                },
            ),
            oxc_span::Span::default(),
        ));
        entry.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(c_prev), RValue::Use(Operand::Copy(Place::Local(c_once)))),
            oxc_span::Span::default(),
        ));
        entry.blocks[b0 as usize].term = Term::Goto(b_loop);

        entry.blocks[b_loop as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(c_loop_eq),
                RValue::Closure {
                    func: "lam.loop.eq".into(),
                    env: Vec::new(),
                    env_shape: 0,
                    kind: ClosureKind::Fresh,
                    function_kind: FunctionKind::Arrow,
                },
            ),
            oxc_span::Span::default(),
        ));
        entry.blocks[b_loop as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(eq),
                RValue::Binary(
                    BinOp::Eq,
                    Operand::Copy(Place::Local(c_loop_eq)),
                    Operand::Copy(Place::Local(c_prev)),
                ),
            ),
            oxc_span::Span::default(),
        ));
        entry.blocks[b_loop as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(c_loop_call),
                RValue::Closure {
                    func: "lam.loop.call".into(),
                    env: Vec::new(),
                    env_shape: 0,
                    kind: ClosureKind::Fresh,
                    function_kind: FunctionKind::Arrow,
                },
            ),
            oxc_span::Span::default(),
        ));
        entry.blocks[b_loop as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Closure(Operand::Copy(Place::Local(c_loop_call))),
                args: vec![Operand::Const(Const::Int(0))],
            }),
            oxc_span::Span::default(),
        ));
        entry.blocks[b_loop as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(eq)), then: b_exit, else_: b_loop };
        entry.blocks[b_exit as usize].term = Term::Return(None);

        let mut bodies = vec![entry];
        let mut strings = Vec::new();
        globals(&mut bodies, &mut strings, 8);

        let entry = &bodies[0];
        let find_kind = |sym: &str| {
            entry.blocks.iter().flat_map(|b| &b.stmts).find_map(|st| {
                if let StmtKind::Assign(_, RValue::Closure { func, kind, .. }) = &st.kind
                    && func == sym
                {
                    Some(*kind)
                } else {
                    None
                }
            })
        };
        assert_eq!(find_kind("lam.once"), Some(ClosureKind::Static));
        assert_eq!(find_kind("lam.loop.eq"), Some(ClosureKind::Fresh));
        assert_eq!(find_kind("lam.loop.call"), Some(ClosureKind::Static));
        assert!(crate::verify::verify(entry).is_ok());
    }

    #[test]
    fn cse_per_key_callback_purity_allows_pure_prop_and_rejects_impure_prop() {
        // String table: 0 = "value", 1 = "secret".
        let mut strings = vec!["value".to_string(), "secret".to_string()];

        // `ts.property.get.0(recv, key, argc)` has an impure getter arm ONLY for "secret".
        let mut prop_get = Body::new("ts.property.get.0".into(), (Ty::Unknown, Repr::F64));
        let p_recv = prop_get.new_local(Ty::Unknown, Repr::F64, None);
        let p_key = prop_get.new_local(Ty::Str, Repr::F64, None);
        let p_argc = prop_get.new_local(Ty::Num, Repr::Int, None);
        prop_get.params.extend([p_recv, p_key, p_argc]);
        let is_secret = prop_get.new_temp(Ty::Bool, Repr::Int);
        let p0 = prop_get.new_block();
        let p_secret = prop_get.new_block();
        let p_default = prop_get.new_block();
        prop_get.blocks[p0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_secret),
                RValue::Call {
                    func: Callee::Runtime("ts_str_eq"),
                    args: vec![Operand::Copy(Place::Local(p_key)), Operand::Const(Const::Str(1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        prop_get.blocks[p0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(is_secret)),
            then: p_secret,
            else_: p_default,
        };
        prop_get.blocks[p_secret as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Global("g.side".into()), RValue::Use(Operand::Const(Const::Int(1)))),
            oxc_span::Span::default(),
        ));
        prop_get.blocks[p_secret as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));
        prop_get.blocks[p_default as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        // Register `ts.property.get.0` via `ts_map_set_property_get`.
        let mut reg_body = Body::new("register_cb".into(), (Ty::Void, Repr::Int));
        let m = reg_body.new_local(Ty::Unknown, Repr::F64, None);
        reg_body.params.push(m);
        let rb = reg_body.new_block();
        reg_body.blocks[rb as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_map_set_property_get"),
                args: vec![Operand::Copy(Place::Local(m)), Operand::Const(Const::FnRef("ts.property.get.0".into()))],
            }),
            oxc_span::Span::default(),
        ));
        reg_body.blocks[rb as usize].term = Term::Return(None);

        // `ts.desc.get.0` reads `"value"` via `ts_unknown_member(subj, "value")` -> pure!
        // `ts.desc.get.1` reads `"secret"` via `ts_unknown_member(subj, "secret")` -> impure!
        let make_unk_getter = |name: &str, sid: u32| {
            let mut b = Body::new(name.into(), (Ty::Unknown, Repr::F64));
            let s = b.new_local(Ty::Unknown, Repr::F64, None);
            b.params.push(s);
            let out = b.new_temp(Ty::Unknown, Repr::F64);
            let bb = b.new_block();
            b.blocks[bb as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::Call {
                        func: Callee::Runtime("ts_unknown_member"),
                        args: vec![Operand::Copy(Place::Local(s)), Operand::Const(Const::Str(sid))],
                    },
                ),
                oxc_span::Span::default(),
            ));
            b.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));
            b
        };
        let desc_value = make_unk_getter("ts.desc.get.0", 0);
        let desc_secret = make_unk_getter("ts.desc.get.1", 1);

        let mut caller = Body::new("per_key_caller".into(), (Ty::Unknown, Repr::F64));
        let x = caller.new_local(Ty::Unknown, Repr::F64, None);
        caller.params.push(x);
        let v1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let v2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let s1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let s2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let cb = caller.new_block();
        for (dst, callee) in [
            (v1, "ts.desc.get.0"),
            (v2, "ts.desc.get.0"),
            (s1, "ts.desc.get.1"),
            (s2, "ts.desc.get.1"),
        ] {
            caller.blocks[cb as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Call {
                        func: Callee::Static(callee.into()),
                        args: vec![Operand::Copy(Place::Local(x))],
                    },
                ),
                oxc_span::Span::default(),
            ));
        }
        caller.blocks[cb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(s2))));

        let mut bodies = vec![prop_get, reg_body, desc_value, desc_secret, caller];
        globals(&mut bodies, &mut strings, 8);

        let caller = &bodies[4];
        assert_eq!(count_calls_to(caller, "ts.desc.get.0"), 1);
        assert_eq!(count_calls_to(caller, "ts.desc.get.1"), 2);
        assert!(crate::verify::verify(caller).is_ok());
    }

    #[test]
    fn cse_map_proto_get_per_key_purity_allows_pure_prop_with_other_key_getter() {
        // String table: 0 = "value", 1 = "stack".
        let mut strings = vec!["value".to_string(), "stack".to_string()];
        let fn_ty = Ty::Fn(std::sync::Arc::new(FnTy::any_fn()));

        // `ts.property.get.0(recv, key, argc)`: pure on "value" (even with `ts_map_set_query`),
        // calls an opaque getter closure on "stack".
        let mut prop_get = Body::new("ts.property.get.0".into(), (Ty::Unknown, Repr::F64));
        let pg_recv = prop_get.new_local(Ty::Unknown, Repr::F64, None);
        let pg_key = prop_get.new_local(Ty::Str, Repr::F64, None);
        let pg_argc = prop_get.new_local(Ty::Num, Repr::Int, None);
        prop_get.params.extend([pg_recv, pg_key, pg_argc]);
        let pg_is_stack = prop_get.new_temp(Ty::Bool, Repr::Int);
        let pg_clo = prop_get.new_temp(fn_ty.clone(), Repr::F64);
        let pg_out = prop_get.new_temp(Ty::Unknown, Repr::F64);
        let pg0 = prop_get.new_block();
        let pg_stack = prop_get.new_block();
        let pg_val = prop_get.new_block();
        prop_get.blocks[pg0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(pg_is_stack),
                RValue::Call {
                    func: Callee::Runtime("ts_str_eq"),
                    args: vec![Operand::Copy(Place::Local(pg_key)), Operand::Const(Const::Str(1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        prop_get.blocks[pg0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(pg_is_stack)),
            then: pg_stack,
            else_: pg_val,
        };
        prop_get.blocks[pg_stack as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(pg_out),
                RValue::Call {
                    func: Callee::Closure(Operand::Copy(Place::Local(pg_clo))),
                    args: vec![Operand::Const(Const::Int(0))],
                },
            ),
            oxc_span::Span::default(),
        ));
        prop_get.blocks[pg_stack as usize].term = Term::Return(Some(Operand::Copy(Place::Local(pg_out))));
        prop_get.blocks[pg_val as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_map_set_query"),
                args: vec![
                    Operand::Copy(Place::Local(pg_recv)),
                    Operand::Const(Const::FnRef("ts.query.map.0".into())),
                ],
            }),
            oxc_span::Span::default(),
        ));
        prop_get.blocks[pg_val as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        // `ts.map.proto_get(proto, key, recv)`: switches on `proto`'s `DescId` FIRST,
        // has a shape arm with a `"stack"` getter + fallback to `ts.property.get.0`,
        // and an iface arm calling `Callee::Bound` (`view_index_get`).
        let mut proto_get = Body::new("ts.map.proto_get".into(), (Ty::Unknown, Repr::F64));
        let mp_proto = proto_get.new_local(Ty::Unknown, Repr::F64, None);
        let mp_key = proto_get.new_local(Ty::Str, Repr::F64, None);
        let mp_recv = proto_get.new_local(Ty::Unknown, Repr::F64, None);
        proto_get.params.extend([mp_proto, mp_key, mp_recv]);
        let mp_did = proto_get.new_temp(Ty::Num, Repr::Int);
        let mp_is_stack = proto_get.new_temp(Ty::Bool, Repr::Int);
        let mp_clo = proto_get.new_temp(fn_ty, Repr::F64);
        let mp_iface = proto_get.new_temp(Ty::Iface(1), Repr::F64);
        let mp_out = proto_get.new_temp(Ty::Unknown, Repr::F64);
        let mp0 = proto_get.new_block();
        let mp_shape = proto_get.new_block();
        let mp_shape_getter = proto_get.new_block();
        let mp_shape_prop = proto_get.new_block();
        let mp_iface_bb = proto_get.new_block();
        let mp_def = proto_get.new_block();
        proto_get.blocks[mp0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(mp_did), RValue::DescId(Operand::Copy(Place::Local(mp_proto)))),
            oxc_span::Span::default(),
        ));
        proto_get.blocks[mp0 as usize].term = Term::Switch {
            scrutinee: Operand::Copy(Place::Local(mp_did)),
            arms: vec![(Const::Int(1), mp_shape), (Const::Int(2), mp_iface_bb)],
            default: mp_def,
        };
        proto_get.blocks[mp_shape as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(mp_is_stack),
                RValue::Call {
                    func: Callee::Runtime("ts_str_eq"),
                    args: vec![Operand::Copy(Place::Local(mp_key)), Operand::Const(Const::Str(1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        proto_get.blocks[mp_shape as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(mp_is_stack)),
            then: mp_shape_getter,
            else_: mp_shape_prop,
        };
        proto_get.blocks[mp_shape_getter as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(mp_out),
                RValue::Call {
                    func: Callee::Closure(Operand::Copy(Place::Local(mp_clo))),
                    args: vec![Operand::Const(Const::Int(0))],
                },
            ),
            oxc_span::Span::default(),
        ));
        proto_get.blocks[mp_shape_getter as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(mp_out))));
        proto_get.blocks[mp_shape_prop as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(mp_out),
                RValue::Call {
                    func: Callee::Static("ts.property.get.0".into()),
                    args: vec![
                        Operand::Copy(Place::Local(mp_proto)),
                        Operand::Copy(Place::Local(mp_key)),
                        Operand::Const(Const::Int(1)),
                    ],
                },
            ),
            oxc_span::Span::default(),
        ));
        proto_get.blocks[mp_shape_prop as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(mp_out))));
        proto_get.blocks[mp_iface_bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(mp_out),
                RValue::Call {
                    func: Callee::Bound {
                        witness: Operand::Copy(Place::Local(mp_iface)),
                        view: 1,
                        slot: 3,
                    },
                    args: vec![Operand::Copy(Place::Local(mp_key)), Operand::Const(Const::Int(1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        proto_get.blocks[mp_iface_bb as usize].term =
            Term::Return(Some(Operand::Copy(Place::Local(mp_out))));
        proto_get.blocks[mp_def as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        // Register `ts.map.proto_get` via `ts_map_set_proto`.
        let mut reg_body = Body::new("register_proto_get".into(), (Ty::Void, Repr::Int));
        let rm = reg_body.new_local(Ty::Unknown, Repr::F64, None);
        let rp = reg_body.new_local(Ty::Unknown, Repr::F64, None);
        reg_body.params.extend([rm, rp]);
        let rb = reg_body.new_block();
        reg_body.blocks[rb as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_map_set_proto"),
                args: vec![
                    Operand::Copy(Place::Local(rm)),
                    Operand::Copy(Place::Local(rp)),
                    Operand::Const(Const::FnRef("ts.map.proto_get".into())),
                    Operand::Const(Const::Undef),
                ],
            }),
            oxc_span::Span::default(),
        ));
        reg_body.blocks[rb as usize].term = Term::Return(None);

        let make_unk_getter = |name: &str, sid: u32| {
            let mut b = Body::new(name.into(), (Ty::Unknown, Repr::F64));
            let s = b.new_local(Ty::Unknown, Repr::F64, None);
            b.params.push(s);
            let out = b.new_temp(Ty::Unknown, Repr::F64);
            let bb = b.new_block();
            b.blocks[bb as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(out),
                    RValue::Call {
                        func: Callee::Runtime("ts_unknown_member"),
                        args: vec![Operand::Copy(Place::Local(s)), Operand::Const(Const::Str(sid))],
                    },
                ),
                oxc_span::Span::default(),
            ));
            b.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));
            b
        };
        let desc_value = make_unk_getter("ts.desc.get.0", 0);
        let desc_stack = make_unk_getter("ts.desc.get.1", 1);

        let mut caller = Body::new("proto_get_caller".into(), (Ty::Unknown, Repr::F64));
        let x = caller.new_local(Ty::Unknown, Repr::F64, None);
        caller.params.push(x);
        let v1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let v2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let s1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let s2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let cb = caller.new_block();
        for (dst, callee) in [
            (v1, "ts.desc.get.0"),
            (v2, "ts.desc.get.0"),
            (s1, "ts.desc.get.1"),
            (s2, "ts.desc.get.1"),
        ] {
            caller.blocks[cb as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Call {
                        func: Callee::Static(callee.into()),
                        args: vec![Operand::Copy(Place::Local(x))],
                    },
                ),
                oxc_span::Span::default(),
            ));
        }
        caller.blocks[cb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(s2))));

        let mut bodies = vec![prop_get, proto_get, reg_body, desc_value, desc_stack, caller];
        globals(&mut bodies, &mut strings, 8);

        let caller = &bodies[5];
        assert_eq!(count_calls_to(caller, "ts.desc.get.0"), 1);
        assert_eq!(count_calls_to(caller, "ts.desc.get.1"), 2);
        assert!(crate::verify::verify(caller).is_ok());
    }

    #[test]
    fn cse_iter_step_diamond_with_miss_ret_trampoline_inside_try() {
        let desc_get = make_pure_desc_get("ts.desc.get.0", 5, 1);
        let unbox_slot = make_pure_unbox_slot("ts.unbox.view.7.slot.0");

        let mut caller = Body::new("gen_loop_try".into(), (Ty::Unknown, Repr::F64));
        let state = caller.new_local(Ty::Unknown, Repr::F64, Some("result".into()));
        caller.params.push(state);
        let is1 = caller.new_temp(Ty::Bool, Repr::Int);
        let raw1 = caller.new_temp(Ty::Shape(5), Repr::F64);
        let tmp1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let out1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let is_exit = caller.new_temp(Ty::Bool, Repr::Int);
        let is2 = caller.new_temp(Ty::Bool, Repr::Int);
        let raw2 = caller.new_temp(Ty::Shape(5), Repr::F64);
        let tmp2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let out2 = caller.new_temp(Ty::Unknown, Repr::F64);

        let b_chk1 = caller.new_block();
        let b_hit1 = caller.new_block();
        let b_miss1 = caller.new_block();
        let b_miss_ret1 = caller.new_block();
        let b_join1 = caller.new_block();
        let b_hit2 = caller.new_block();
        let b_miss2 = caller.new_block();
        let b_miss_ret2 = caller.new_block();
        let b_join2 = caller.new_block();
        let b_pad = caller.new_block();
        caller.blocks[b_pad as usize].catches = true;

        // Diamond 1 with 1-block `b_miss_ret1` trampoline (`out1 = Move(tmp1); Goto(b_join1)`)
        caller.blocks[b_chk1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is1),
                RValue::DescIs {
                    value: Operand::Copy(Place::Local(state)),
                    ask: DescAsk::Exact(Ty::Shape(5)),
                    tag: 6,
                },
            ),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_chk1 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is1)), then: b_hit1, else_: b_miss1 };
        caller.blocks[b_hit1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(raw1),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(state)),
                        ty: Ty::Shape(5),
                        slot: SumSlot::Desc,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out1),
                    RValue::Load(Place::Field { base: raw1, index: 1, owner: FieldOwner::Shape(5) }),
                ),
                oxc_span::Span::default(),
            ),
        ]);
        caller.blocks[b_hit1 as usize].term = Term::Goto(b_join1);
        caller.blocks[b_miss1 as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.0".into()),
            args: vec![Operand::Copy(Place::Local(state))],
            dest: Some(Place::Local(tmp1)),
            ret: b_miss_ret1,
            unwind: Some(b_pad),
        };
        caller.blocks[b_miss_ret1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(out1), RValue::Use(Operand::Move(Place::Local(tmp1)))),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_miss_ret1 as usize].term = Term::Goto(b_join1);

        // Intervening pure call + Diamond 2 with 1-block `b_miss_ret2` trampoline
        caller.blocks[b_join1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(is_exit),
                    RValue::Call {
                        func: Callee::Static("ts.unbox.view.7.slot.0".into()),
                        args: vec![Operand::Copy(Place::Local(out1))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(is2),
                    RValue::DescIs {
                        value: Operand::Copy(Place::Local(state)),
                        ask: DescAsk::Exact(Ty::Shape(5)),
                        tag: 6,
                    },
                ),
                oxc_span::Span::default(),
            ),
        ]);
        caller.blocks[b_join1 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(is2)), then: b_hit2, else_: b_miss2 };
        caller.blocks[b_hit2 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(raw2),
                    RValue::SumGet {
                        value: Operand::Copy(Place::Local(state)),
                        ty: Ty::Shape(5),
                        slot: SumSlot::Desc,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(out2),
                    RValue::Load(Place::Field { base: raw2, index: 1, owner: FieldOwner::Shape(5) }),
                ),
                oxc_span::Span::default(),
            ),
        ]);
        caller.blocks[b_hit2 as usize].term = Term::Goto(b_join2);
        caller.blocks[b_miss2 as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.0".into()),
            args: vec![Operand::Copy(Place::Local(state))],
            dest: Some(Place::Local(tmp2)),
            ret: b_miss_ret2,
            unwind: Some(b_pad),
        };
        caller.blocks[b_miss_ret2 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(out2), RValue::Use(Operand::Move(Place::Local(tmp2)))),
            oxc_span::Span::default(),
        ));
        caller.blocks[b_miss_ret2 as usize].term = Term::Goto(b_join2);
        caller.blocks[b_join2 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out2))));
        caller.blocks[b_pad as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut bodies = vec![desc_get, unbox_slot, caller];
        let mut strings = Vec::new();
        globals(&mut bodies, &mut strings, 8);

        let caller = &bodies[2];
        assert_eq!(count_calls_to(caller, "ts.desc.get.0"), 1);
        assert!(matches!(caller.blocks[b_join1 as usize].term, Term::Goto(t) if t == b_join2));
        assert!(matches!(caller.blocks[b_hit2 as usize].term, Term::Unreachable));
        assert!(matches!(caller.blocks[b_miss2 as usize].term, Term::Unreachable));
        assert!(matches!(caller.blocks[b_miss_ret2 as usize].term, Term::Unreachable));
        assert!(crate::verify::verify(caller).is_ok());
    }

    #[test]
    fn cse_map_slot_str_eliminates_redundant_lookup_and_invalidates_on_set() {
        let map_ty = Ty::Map(std::sync::Arc::new(Ty::Str), std::sync::Arc::new(Ty::Shape(3)));

        let count_rt_calls = |body: &Body, rt: &str| -> usize {
            let mut n = 0;
            for blk in &body.blocks {
                for st in &blk.stmts {
                    if let StmtKind::Assign(_, RValue::Call { func: Callee::Runtime(name), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Runtime(name), .. }) = &st.kind
                        && *name == rt
                    {
                        n += 1;
                    }
                }
                if let Term::Call { func: Callee::Runtime(name), .. } = &blk.term
                    && *name == rt
                {
                    n += 1;
                }
            }
            n
        };

        // 1. Positive case: `m2 = holder.mapUnsafe` CSEs to `m1`, and second
        //    `ts_map_slot_str(m2, key)` CSEs to `slot1` (updating `slot2.borrows`).
        let mut hit_body = Body::new("map_slot_cse_hit".into(), (Ty::Shape(3), Repr::F64));
        let holder = hit_body.new_local(Ty::Shape(1), Repr::F64, None);
        let key = hit_body.new_local(Ty::Str, Repr::F64, None);
        hit_body.params.extend([holder, key]);
        let m1 = hit_body.new_temp(map_ty.clone(), Repr::F64);
        let slot1 = hit_body.new_temp(Ty::Shape(3), Repr::F64);
        hit_body.locals[slot1 as usize].boxed = true;
        hit_body.locals[slot1 as usize].borrows = Some(m1);
        let m2 = hit_body.new_temp(map_ty.clone(), Repr::F64);
        let slot2 = hit_body.new_temp(Ty::Shape(3), Repr::F64);
        hit_body.locals[slot2 as usize].boxed = true;
        hit_body.locals[slot2 as usize].borrows = Some(m2);
        let val = hit_body.new_temp(Ty::Shape(3), Repr::F64);
        let hb = hit_body.new_block();
        hit_body.blocks[hb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(m1),
                    RValue::Load(Place::Field { base: holder, index: 0, owner: FieldOwner::Shape(1) }),
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(slot1),
                    RValue::Call {
                        func: Callee::Runtime("ts_map_slot_str"),
                        args: vec![Operand::Copy(Place::Local(m1)), Operand::Copy(Place::Local(key))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(m2),
                    RValue::Load(Place::Field { base: holder, index: 0, owner: FieldOwner::Shape(1) }),
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(slot2),
                    RValue::Call {
                        func: Callee::Runtime("ts_map_slot_str"),
                        args: vec![Operand::Copy(Place::Local(m2)), Operand::Copy(Place::Local(key))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(val), RValue::Load(Place::Cell(slot2))),
                oxc_span::Span::default(),
            ),
        ]);
        hit_body.blocks[hb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(val))));

        // 2. Negative case: `ts_map_set_str` in between must invalidate `ts_map_slot_str` CSE.
        let mut set_body = Body::new("map_slot_cse_invalidate".into(), (Ty::Shape(3), Repr::F64));
        let sm = set_body.new_local(map_ty, Repr::F64, None);
        let sk = set_body.new_local(Ty::Str, Repr::F64, None);
        set_body.params.extend([sm, sk]);
        let ss1 = set_body.new_temp(Ty::Shape(3), Repr::F64);
        set_body.locals[ss1 as usize].boxed = true;
        set_body.locals[ss1 as usize].borrows = Some(sm);
        let ss2 = set_body.new_temp(Ty::Shape(3), Repr::F64);
        set_body.locals[ss2 as usize].boxed = true;
        set_body.locals[ss2 as usize].borrows = Some(sm);
        let sval = set_body.new_temp(Ty::Shape(3), Repr::F64);
        let sb = set_body.new_block();
        set_body.blocks[sb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ss1),
                    RValue::Call {
                        func: Callee::Runtime("ts_map_slot_str"),
                        args: vec![Operand::Copy(Place::Local(sm)), Operand::Copy(Place::Local(sk))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_map_set_str"),
                    args: vec![
                        Operand::Copy(Place::Local(sm)),
                        Operand::Copy(Place::Local(sk)),
                        Operand::Const(Const::Int(1)),
                    ],
                }),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ss2),
                    RValue::Call {
                        func: Callee::Runtime("ts_map_slot_str"),
                        args: vec![Operand::Copy(Place::Local(sm)), Operand::Copy(Place::Local(sk))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(sval), RValue::Load(Place::Cell(ss2))),
                oxc_span::Span::default(),
            ),
        ]);
        set_body.blocks[sb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(sval))));

        let mut bodies = vec![hit_body, set_body];
        let mut strings = Vec::new();
        globals(&mut bodies, &mut strings, 8);

        assert_eq!(count_rt_calls(&bodies[0], "ts_map_slot_str"), 1);
        assert_eq!(bodies[0].locals[slot2 as usize].borrows, Some(m1));
        assert!(crate::verify::verify(&bodies[0]).is_ok());

        assert_eq!(count_rt_calls(&bodies[1], "ts_map_slot_str"), 2);
        assert!(crate::verify::verify(&bodies[1]).is_ok());
    }

    #[test]
    fn cse_gen_loop_lambda_pattern_with_str_prop_get_and_view_prop_read() {
        let mut strings = vec![
            "value".to_string(),
            "_tag".to_string(),
            "~effect/Exit".to_string(),
            "mapUnsafe".to_string(),
        ];

        // `ts.property.get.29(s, key, inherited)`: string property adapter using
        // `ts_index_key` + `BinOp::Ge`/`Lt`/`BitAnd` + emit-only `ts.str.index.i`.
        let mut str_pg = Body::new("ts.property.get.29".into(), (Ty::Unknown, Repr::F64));
        let sp_recv = str_pg.new_local(Ty::Str, Repr::F64, None);
        let sp_key = str_pg.new_local(Ty::Str, Repr::F64, None);
        let sp_inh = str_pg.new_local(Ty::Num, Repr::Int, None);
        str_pg.params.extend([sp_recv, sp_key, sp_inh]);
        let sp_idx = str_pg.new_temp(Ty::Num, Repr::Int);
        let sp_len = str_pg.new_temp(Ty::Num, Repr::Int);
        let sp_lo = str_pg.new_temp(Ty::Bool, Repr::Int);
        let sp_hi = str_pg.new_temp(Ty::Bool, Repr::Int);
        let sp_in = str_pg.new_temp(Ty::Bool, Repr::Int);
        let sp_ch = str_pg.new_temp(Ty::Str, Repr::F64);
        let sp_out = str_pg.new_temp(Ty::Unknown, Repr::F64);
        let sp0 = str_pg.new_block();
        let sp_at = str_pg.new_block();
        let sp_named = str_pg.new_block();
        str_pg.blocks[sp0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sp_idx),
                    RValue::Call {
                        func: Callee::Runtime("ts_index_key"),
                        args: vec![Operand::Copy(Place::Local(sp_key))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sp_len),
                    RValue::Call {
                        func: Callee::Runtime("ts_str_u16_len"),
                        args: vec![Operand::Copy(Place::Local(sp_recv))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sp_lo),
                    RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(sp_idx)), Operand::Const(Const::Int(0))),
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sp_hi),
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(sp_idx)), Operand::Copy(Place::Local(sp_len))),
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sp_in),
                    RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(sp_lo)), Operand::Copy(Place::Local(sp_hi))),
                ),
                oxc_span::Span::default(),
            ),
        ]);
        str_pg.blocks[sp0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(sp_in)),
            then: sp_at,
            else_: sp_named,
        };
        str_pg.blocks[sp_at as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sp_ch),
                    RValue::Call {
                        func: Callee::Static("ts.str.index.i".into()),
                        args: vec![Operand::Copy(Place::Local(sp_recv)), Operand::Copy(Place::Local(sp_idx))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sp_out),
                    RValue::SumNew {
                        tag: 2,
                        value: Operand::Copy(Place::Local(sp_ch)),
                        slot: SumSlot::Ptr,
                        desc: None,
                        on_stack: false,
                    },
                ),
                oxc_span::Span::default(),
            ),
        ]);
        str_pg.blocks[sp_at as usize].term = Term::Return(Some(Operand::Copy(Place::Local(sp_out))));
        str_pg.blocks[sp_named as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        // `ts.described.get.2(u, key, inherited)` uses `view_index_get` (`Callee::Bound`).
        let mut desc_get2 = Body::new("ts.described.get.2".into(), (Ty::Unknown, Repr::F64));
        let dg_u = desc_get2.new_local(Ty::Iface(1), Repr::F64, None);
        let dg_k = desc_get2.new_local(Ty::Str, Repr::F64, None);
        let dg_i = desc_get2.new_local(Ty::Num, Repr::Int, None);
        desc_get2.params.extend([dg_u, dg_k, dg_i]);
        let dg_out = desc_get2.new_temp(Ty::Unknown, Repr::F64);
        let dgb = desc_get2.new_block();
        desc_get2.blocks[dgb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(dg_out),
                RValue::Call {
                    func: Callee::Bound { witness: Operand::Copy(Place::Local(dg_u)), view: 1, slot: 3 },
                    args: vec![Operand::Copy(Place::Local(dg_k)), Operand::Const(Const::Int(1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        desc_get2.blocks[dgb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(dg_out))));

        // `ts.view_ops.get_str(u, key)` delegates to `ts.described.get.2`.
        let mut vops_get = Body::new("ts.view_ops.get_str".into(), (Ty::Unknown, Repr::F64));
        let vo_u = vops_get.new_local(Ty::Iface(1), Repr::F64, None);
        let vo_k = vops_get.new_local(Ty::Str, Repr::F64, None);
        vops_get.params.extend([vo_u, vo_k]);
        let vo_out = vops_get.new_temp(Ty::Unknown, Repr::F64);
        let vob = vops_get.new_block();
        vops_get.blocks[vob as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(vo_out),
                RValue::Call {
                    func: Callee::Static("ts.described.get.2".into()),
                    args: vec![
                        Operand::Copy(Place::Local(vo_u)),
                        Operand::Copy(Place::Local(vo_k)),
                        Operand::Const(Const::Int(1)),
                    ],
                },
            ),
            oxc_span::Span::default(),
        ));
        vops_get.blocks[vob as usize].term = Term::Return(Some(Operand::Copy(Place::Local(vo_out))));

        // `ts.map.proto_get(proto, key, recv)`: impure getter on `"mapUnsafe"`,
        // otherwise `view_index_get` (`Callee::Bound`).
        let mut proto_get = Body::new("ts.map.proto_get".into(), (Ty::Unknown, Repr::F64));
        let mp_p = proto_get.new_local(Ty::Iface(1), Repr::F64, None);
        let mp_k = proto_get.new_local(Ty::Str, Repr::F64, None);
        let mp_r = proto_get.new_local(Ty::Unknown, Repr::F64, None);
        proto_get.params.extend([mp_p, mp_k, mp_r]);
        let mp_is_mu = proto_get.new_temp(Ty::Bool, Repr::Int);
        let mp_out = proto_get.new_temp(Ty::Unknown, Repr::F64);
        let mp0 = proto_get.new_block();
        let mp_mu = proto_get.new_block();
        let mp_else = proto_get.new_block();
        proto_get.blocks[mp0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(mp_is_mu),
                RValue::Call {
                    func: Callee::Runtime("ts_str_eq"),
                    args: vec![Operand::Copy(Place::Local(mp_k)), Operand::Const(Const::Str(3))],
                },
            ),
            oxc_span::Span::default(),
        ));
        proto_get.blocks[mp0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(mp_is_mu)),
            then: mp_mu,
            else_: mp_else,
        };
        proto_get.blocks[mp_mu as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Global("g_mu".into()), RValue::Use(Operand::Const(Const::Int(1)))),
            oxc_span::Span::default(),
        ));
        proto_get.blocks[mp_mu as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));
        proto_get.blocks[mp_else as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(mp_out),
                RValue::Call {
                    func: Callee::Bound { witness: Operand::Copy(Place::Local(mp_p)), view: 1, slot: 3 },
                    args: vec![Operand::Copy(Place::Local(mp_k)), Operand::Const(Const::Int(1))],
                },
            ),
            oxc_span::Span::default(),
        ));
        proto_get.blocks[mp_else as usize].term = Term::Return(Some(Operand::Copy(Place::Local(mp_out))));

        // Register both `ts.map.proto_get` and `ts.view_ops.get_str`.
        let mut reg_body = Body::new("register_all".into(), (Ty::Void, Repr::Int));
        let rm = reg_body.new_local(Ty::Unknown, Repr::F64, None);
        let rp = reg_body.new_local(Ty::Unknown, Repr::F64, None);
        reg_body.params.extend([rm, rp]);
        let r_view = reg_body.new_temp(Ty::Unknown, Repr::F64);
        let rb = reg_body.new_block();
        reg_body.blocks[rb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_map_set_proto"),
                    args: vec![
                        Operand::Copy(Place::Local(rm)),
                        Operand::Copy(Place::Local(rp)),
                        Operand::Const(Const::FnRef("ts.map.proto_get".into())),
                        Operand::Const(Const::Int(0)),
                    ],
                }),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(r_view),
                    RValue::Call {
                        func: Callee::Runtime("ts_map_new_view"),
                        args: vec![Operand::Copy(Place::Local(rm))],
                    },
                ),
                oxc_span::Span::default(),
            ),
        ]);
        reg_body.blocks[rb as usize].term = Term::Return(None);

        // `ts.desc.rest_get(obj, key)` calls `ts_map_property_get`.
        let mut rest_get = Body::new("ts.desc.rest_get".into(), (Ty::Unknown, Repr::F64));
        let rg_o = rest_get.new_local(Ty::Unknown, Repr::F64, None);
        let rg_k = rest_get.new_local(Ty::Str, Repr::F64, None);
        rest_get.params.extend([rg_o, rg_k]);
        let rg_out = rest_get.new_temp(Ty::Unknown, Repr::F64);
        let rgb = rest_get.new_block();
        rest_get.blocks[rgb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(rg_out),
                RValue::Call {
                    func: Callee::Runtime("ts_map_property_get"),
                    args: vec![Operand::Copy(Place::Local(rg_o)), Operand::Copy(Place::Local(rg_k))],
                },
            ),
            oxc_span::Span::default(),
        ));
        rest_get.blocks[rgb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(rg_out))));

        let make_desc_getter = |name: &str, sid: u32| {
            let mut b = Body::new(name.into(), (Ty::Unknown, Repr::F64));
            let s = b.new_local(Ty::Unknown, Repr::F64, None);
            b.params.push(s);
            let t1 = b.new_temp(Ty::Unknown, Repr::F64);
            let t2 = b.new_temp(Ty::Unknown, Repr::F64);
            let bb = b.new_block();
            b.blocks[bb as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(t1),
                        RValue::Call {
                            func: Callee::Static("ts.desc.rest_get".into()),
                            args: vec![Operand::Copy(Place::Local(s)), Operand::Const(Const::Str(sid))],
                        },
                    ),
                    oxc_span::Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(t2),
                        RValue::Call {
                            func: Callee::Runtime("ts_unknown_member"),
                            args: vec![Operand::Copy(Place::Local(t1)), Operand::Const(Const::Str(sid))],
                        },
                    ),
                    oxc_span::Span::default(),
                ),
            ]);
            b.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(t2))));
            b
        };
        let desc_get_val = make_desc_getter("ts.desc.get.9", 0);
        let desc_get_tag = make_desc_getter("ts.desc.get.10", 1);

        // `ts.unbox.view.7(u)` calls `ts_unknown_record` and builds `Ty::Iface(7)`.
        let mut unbox7 = Body::new("ts.unbox.view.7".into(), (Ty::Iface(7), Repr::F64));
        let u7_in = unbox7.new_local(Ty::Unknown, Repr::F64, None);
        unbox7.params.push(u7_in);
        let u7_rec = unbox7.new_temp(Ty::Dict(std::sync::Arc::new(Ty::Unknown)), Repr::F64);
        let u7_out = unbox7.new_temp(Ty::Iface(7), Repr::F64);
        let u7b = unbox7.new_block();
        unbox7.blocks[u7b as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u7_rec),
                    RValue::Call {
                        func: Callee::Runtime("ts_unknown_record"),
                        args: vec![Operand::Copy(Place::Local(u7_in))],
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(u7_out),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(u7_rec)),
                        vtable: "vt.7.Record".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                oxc_span::Span::default(),
            ),
        ]);
        unbox7.blocks[u7b as usize].term = Term::Return(Some(Operand::Copy(Place::Local(u7_out))));

        // `vt.pread.0(recv)` reads `"~effect/Exit"` via `ts_map_property_get`.
        let mut vt_pread = Body::new("vt.pread.0".into(), (Ty::Unknown, Repr::F64));
        let vp_r = vt_pread.new_local(Ty::Unknown, Repr::F64, None);
        vt_pread.params.push(vp_r);
        let vp_out = vt_pread.new_temp(Ty::Unknown, Repr::F64);
        let vpb = vt_pread.new_block();
        vt_pread.blocks[vpb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(vp_out),
                RValue::Call {
                    func: Callee::Runtime("ts_map_property_get"),
                    args: vec![Operand::Copy(Place::Local(vp_r)), Operand::Const(Const::Str(2))],
                },
            ),
            oxc_span::Span::default(),
        ));
        vt_pread.blocks[vpb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(vp_out))));

        // Caller inside `try`: `v1 = ts.desc.get.9(res)` -> `isExit` (`ts.unbox.view.7` +
        // inline_flow-split `Term::Call(ts_require_property_receiver)` with outer `S_ret` +
        // `Stmt(Callee::Bound)` with `S_prop`) -> `v2 = ts.desc.get.9(res)` ->
        // `tag = ts.desc.get.10(v2)` -> `v3 = ts.desc.get.9(res)`.
        let s_prop = oxc_span::Span::new(100, 120);
        let s_ret = oxc_span::Span::new(80, 150);
        let mut caller = Body::new("lambda.21963".into(), (Ty::Unknown, Repr::F64));
        let res = caller.new_local(Ty::Unknown, Repr::F64, Some("result".into()));
        caller.params.push(res);
        let v1 = caller.new_temp(Ty::Unknown, Repr::F64);
        let w = caller.new_temp(Ty::Iface(7), Repr::F64);
        let marker = caller.new_temp(Ty::Unknown, Repr::F64);
        let v2 = caller.new_temp(Ty::Unknown, Repr::F64);
        let tag = caller.new_temp(Ty::Unknown, Repr::F64);
        let v3 = caller.new_temp(Ty::Unknown, Repr::F64);

        let b0 = caller.new_block();
        let b1 = caller.new_block();
        let b2 = caller.new_block();
        let b3 = caller.new_block();
        let b4 = caller.new_block();
        let b5 = caller.new_block();
        let b_pad = caller.new_block();
        caller.blocks[b_pad as usize].catches = true;

        caller.blocks[b0 as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.9".into()),
            args: vec![Operand::Copy(Place::Local(res))],
            dest: Some(Place::Local(v1)),
            ret: b1,
            unwind: Some(b_pad),
        };
        caller.blocks[b1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(w),
                RValue::Call {
                    func: Callee::Static("ts.unbox.view.7".into()),
                    args: vec![Operand::Copy(Place::Local(v1))],
                },
            ),
            s_prop,
        ));
        caller.blocks[b1 as usize].span = s_ret;
        caller.blocks[b1 as usize].term = Term::Call {
            func: Callee::Runtime("ts_require_property_receiver"),
            args: vec![Operand::Copy(Place::Local(w))],
            dest: None,
            ret: b2,
            unwind: Some(b_pad),
        };
        caller.blocks[b2 as usize].stmts.extend([
            Stmt::new(StmtKind::Eval(RValue::Use(Operand::Const(Const::Undef))), s_prop),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(marker),
                    RValue::Call {
                        func: Callee::Bound { witness: Operand::Copy(Place::Local(w)), view: 7, slot: 0 },
                        args: vec![Operand::Const(Const::Int(0))],
                    },
                ),
                s_prop,
            ),
        ]);
        caller.blocks[b2 as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.9".into()),
            args: vec![Operand::Copy(Place::Local(res))],
            dest: Some(Place::Local(v2)),
            ret: b3,
            unwind: Some(b_pad),
        };
        caller.blocks[b3 as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.10".into()),
            args: vec![Operand::Copy(Place::Local(v2))],
            dest: Some(Place::Local(tag)),
            ret: b4,
            unwind: Some(b_pad),
        };
        caller.blocks[b4 as usize].term = Term::Call {
            func: Callee::Static("ts.desc.get.9".into()),
            args: vec![Operand::Copy(Place::Local(res))],
            dest: Some(Place::Local(v3)),
            ret: b5,
            unwind: Some(b_pad),
        };
        caller.blocks[b5 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(v3))));
        caller.blocks[b_pad as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut bodies = vec![
            str_pg,
            desc_get2,
            vops_get,
            proto_get,
            reg_body,
            rest_get,
            desc_get_val,
            desc_get_tag,
            unbox7,
            vt_pread,
            caller,
        ];
        globals(&mut bodies, &mut strings, 8);

        let caller = &bodies[10];
        assert_eq!(count_calls_to(caller, "ts.desc.get.9"), 1);
        assert!(crate::verify::verify(caller).is_ok());
    }

    #[test]
    fn cse_view_prop_read_soundness_rejects_impure_vt_pread_and_mismatched_spans() {
        let make_caller = |req_span: oxc_span::Span, bound_span: oxc_span::Span| {
            let mut b = Body::new("caller".into(), (Ty::Unknown, Repr::F64));
            let res = b.new_local(Ty::Unknown, Repr::F64, None);
            let w = b.new_local(Ty::Iface(7), Repr::F64, None);
            b.params.extend([res, w]);
            let v1 = b.new_temp(Ty::Unknown, Repr::F64);
            let m = b.new_temp(Ty::Unknown, Repr::F64);
            let v2 = b.new_temp(Ty::Unknown, Repr::F64);
            let bb = b.new_block();
            b.blocks[bb as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(v1),
                        RValue::Call {
                            func: Callee::Static("ts.desc.get.9".into()),
                            args: vec![Operand::Copy(Place::Local(res))],
                        },
                    ),
                    oxc_span::Span::new(1, 5),
                ),
                Stmt::new(
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Runtime("ts_require_property_receiver"),
                        args: vec![Operand::Copy(Place::Local(w))],
                    }),
                    req_span,
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(m),
                        RValue::Call {
                            func: Callee::Bound { witness: Operand::Copy(Place::Local(w)), view: 7, slot: 0 },
                            args: vec![Operand::Const(Const::Int(0))],
                        },
                    ),
                    bound_span,
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(v2),
                        RValue::Call {
                            func: Callee::Static("ts.desc.get.9".into()),
                            args: vec![Operand::Copy(Place::Local(res))],
                        },
                    ),
                    oxc_span::Span::new(50, 60),
                ),
            ]);
            b.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(v2))));
            b
        };

        // Case A: impure `vt.pread.0` mutates a global -> must NOT CSE across `Callee::Bound`.
        let mut impure_vt = Body::new("vt.pread.0".into(), (Ty::Unknown, Repr::F64));
        let iv_r = impure_vt.new_local(Ty::Unknown, Repr::F64, None);
        impure_vt.params.push(iv_r);
        let iv_b = impure_vt.new_block();
        impure_vt.blocks[iv_b as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Global("g_side_effect".into()), RValue::Use(Operand::Const(Const::Int(1)))),
            oxc_span::Span::default(),
        ));
        impure_vt.blocks[iv_b as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut bodies_a = vec![
            make_pure_desc_get("ts.desc.get.9", 5, 0),
            impure_vt,
            make_caller(oxc_span::Span::new(10, 20), oxc_span::Span::new(10, 20)),
        ];
        let mut strings_a = Vec::new();
        globals(&mut bodies_a, &mut strings_a, 8);
        assert_eq!(count_calls_to(&bodies_a[2], "ts.desc.get.9"), 2);
        assert!(crate::verify::verify(&bodies_a[2]).is_ok());

        // Case B: pure `vt.pread.0`, but mismatched spans (`Object.assign(w); w.mutate()`) -> must NOT CSE.
        let mut pure_vt = Body::new("vt.pread.0".into(), (Ty::Unknown, Repr::F64));
        let pv_r = pure_vt.new_local(Ty::Unknown, Repr::F64, None);
        pure_vt.params.push(pv_r);
        let pv_b = pure_vt.new_block();
        pure_vt.blocks[pv_b as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut bodies_b = vec![
            make_pure_desc_get("ts.desc.get.9", 5, 0),
            pure_vt,
            make_caller(oxc_span::Span::new(10, 25), oxc_span::Span::new(30, 45)),
        ];
        let mut strings_b = Vec::new();
        globals(&mut bodies_b, &mut strings_b, 8);
        assert_eq!(count_calls_to(&bodies_b[2], "ts.desc.get.9"), 2);
        assert!(crate::verify::verify(&bodies_b[2]).is_ok());
    }

    #[test]
    fn cse_typed_map_get_str_unknown_own_is_no_write_and_cses_only_on_ty_map() {
        let count_rt_calls = |body: &Body, rt: &str| -> usize {
            body.blocks
                .iter()
                .flat_map(|blk| blk.stmts.iter())
                .filter(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Assign(_, RValue::Call { func: Callee::Runtime(name), .. })
                        | StmtKind::Eval(RValue::Call { func: Callee::Runtime(name), .. })
                            if *name == rt
                    )
                })
                .count()
        };
        let count_field_loads = |body: &Body| -> usize {
            body.blocks
                .iter()
                .flat_map(|blk| blk.stmts.iter())
                .filter(|st| matches!(&st.kind, StmtKind::Assign(_, RValue::Load(Place::Field { .. }))))
                .count()
        };

        // Register an impure `ts.map.proto_get` so `map_get_global_no_write == false`.
        let mut impure_cb = Body::new("ts.map.proto_get".into(), (Ty::Unknown, Repr::F64));
        let ic_m = impure_cb.new_local(Ty::Unknown, Repr::F64, None);
        let ic_k = impure_cb.new_local(Ty::Str, Repr::F64, None);
        impure_cb.params.extend([ic_m, ic_k]);
        let ic_b = impure_cb.new_block();
        impure_cb.blocks[ic_b as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Global("g_map_getter".into()), RValue::Use(Operand::Const(Const::Int(1)))),
            oxc_span::Span::default(),
        ));
        impure_cb.blocks[ic_b as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        let mut reg_cb = Body::new("reg_impure_cb".into(), (Ty::Void, Repr::Int));
        let rm = reg_cb.new_local(Ty::Unknown, Repr::F64, None);
        reg_cb.params.push(rm);
        let rb = reg_cb.new_block();
        reg_cb.blocks[rb as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_map_set_property_get"),
                args: vec![
                    Operand::Copy(Place::Local(rm)),
                    Operand::Const(Const::FnRef("ts.map.proto_get".into())),
                ],
            }),
            oxc_span::Span::default(),
        ));
        reg_cb.blocks[rb as usize].term = Term::Return(None);

        let make_lookup_body = |name: &str, m_ty: Ty| {
            let mut b = Body::new(name.into(), (Ty::Unknown, Repr::F64));
            let holder = b.new_local(Ty::Shape(1), Repr::F64, None);
            let key = b.new_local(Ty::Str, Repr::F64, None);
            b.params.extend([holder, key]);
            let m1 = b.new_temp(m_ty.clone(), Repr::F64);
            let v1 = b.new_temp(Ty::Unknown, Repr::F64);
            let m2 = b.new_temp(m_ty, Repr::F64);
            let v2 = b.new_temp(Ty::Unknown, Repr::F64);
            let bb = b.new_block();
            b.blocks[bb as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(m1),
                        RValue::Load(Place::Field { base: holder, index: 0, owner: FieldOwner::Shape(1) }),
                    ),
                    oxc_span::Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(v1),
                        RValue::Call {
                            func: Callee::Runtime("ts_map_get_str_unknown_own"),
                            args: vec![Operand::Copy(Place::Local(m1)), Operand::Copy(Place::Local(key))],
                        },
                    ),
                    oxc_span::Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(m2),
                        RValue::Load(Place::Field { base: holder, index: 0, owner: FieldOwner::Shape(1) }),
                    ),
                    oxc_span::Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(v2),
                        RValue::Call {
                            func: Callee::Runtime("ts_map_get_str_unknown_own"),
                            args: vec![Operand::Copy(Place::Local(m2)), Operand::Copy(Place::Local(key))],
                        },
                    ),
                    oxc_span::Span::default(),
                ),
            ]);
            b.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(v2))));
            b
        };

        let map_body = make_lookup_body(
            "typed_map_lookup",
            Ty::Map(std::sync::Arc::new(Ty::Str), std::sync::Arc::new(Ty::Unknown)),
        );
        let dict_body = make_lookup_body(
            "dict_lookup",
            Ty::Dict(std::sync::Arc::new(Ty::Unknown)),
        );

        let mut bodies = vec![impure_cb, reg_cb, map_body, dict_body];
        let mut strings = Vec::new();
        globals(&mut bodies, &mut strings, 8);

        assert_eq!(count_field_loads(&bodies[2]), 1);
        assert_eq!(count_rt_calls(&bodies[2], "ts_map_get_str_unknown_own"), 1);
        assert!(crate::verify::verify(&bodies[2]).is_ok());

        assert_eq!(count_field_loads(&bodies[3]), 2);
        assert_eq!(count_rt_calls(&bodies[3], "ts_map_get_str_unknown_own"), 2);
        assert!(crate::verify::verify(&bodies[3]).is_ok());
    }
}
