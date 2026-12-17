use num_bigint::{BigInt, Sign};
use num_traits::{FromPrimitive, ToPrimitive};

use crate::mir::*;
use crate::ty::Ty;

mod globals;
pub use globals::run as globals;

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

#[derive(Clone)]
struct SumDef {
    tag: u8,
    slot: crate::ty::SumSlot,
    desc: Option<Ty>,
    val: Option<Value>,
    src: Option<LocalId>,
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
            Some(def) if def.slot == *slot => def.val.clone().ok_or(Fact::Unknown),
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
                let val = operand(value, &facts, strings).ok();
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
                    Some(SumDef { tag: *tag, slot: *slot, desc: desc.clone(), val, src });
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
                    Term::Call { func: Callee::Runtime(name), args, .. } => runtime(name, args, &facts, strings),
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
            && let Ok(value) = runtime(name, args, &facts, strings)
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
