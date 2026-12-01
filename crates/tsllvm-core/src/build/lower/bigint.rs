use super::super::*;
use super::Cx;

fn int(value: i64) -> Operand { Operand::Const(Const::Int(value)) }

fn shift_count(e: &Expression<'_>) -> Option<i64> {
    match e {
        Expression::BigIntLiteral(v) => v.raw?.as_str().trim_end_matches('n').replace('_', "").parse().ok(),
        Expression::UnaryExpression(v) if v.operator == UnaryOperator::UnaryNegation =>
            shift_count(&v.argument)?.checked_neg(),
        Expression::ParenthesizedExpression(v) => shift_count(&v.expression),
        _ => None,
    }
}

impl<'a> Builder<'a> {
    // Low-bit demand propagates through modular arithmetic. A right shift
    // demands the discarded bits too; division cannot discard operand bits.
    fn bigint_integer(&mut self, e: &'a Expression<'a>, bits: u32, args: &mut Vec<Operand>) -> R<IntegerExpr> {
        let op = match e {
            Expression::ParenthesizedExpression(v) => return self.bigint_integer(&v.expression, bits, args),
            Expression::BinaryExpression(v) => {
                use BinaryOperator as B;
                let binary = match v.operator {
                    B::Addition => Some(BinOp::Add), B::Subtraction => Some(BinOp::Sub),
                    B::Multiplication => Some(BinOp::Mul), B::BitwiseAnd => Some(BinOp::BitAnd),
                    B::BitwiseOR => Some(BinOp::BitOr), B::BitwiseXOR => Some(BinOp::BitXor),
                    _ => None,
                };
                if let Some(binary) = binary {
                    let a = self.bigint_integer(&v.left, bits, args)?;
                    let b = self.bigint_integer(&v.right, bits, args)?;
                    IntegerOp::Binary(binary, Box::new(a), Box::new(b))
                } else if matches!(v.operator, B::ShiftLeft | B::ShiftRight)
                    && let Some(count) = shift_count(&v.right)
                    && let Some(right) = if v.operator == B::ShiftRight { Some(count) } else { count.checked_neg() }
                    && right.unsigned_abs() <= 128
                    && i64::from(bits) + right.max(0) <= 128
                {
                    let value = self.bigint_integer(&v.left, bits + right.max(0) as u32, args)?;
                    IntegerOp::Shift { right, value: Box::new(value) }
                } else {
                    return self.bigint_integer_leaf(e, bits, args);
                }
            }
            Expression::UnaryExpression(v) if matches!(v.operator, UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot) => {
                let value = self.bigint_integer(&v.argument, bits, args)?;
                IntegerOp::Unary { negate: v.operator == UnaryOperator::UnaryNegation, value: Box::new(value) }
            }
            _ => return self.bigint_integer_leaf(e, bits, args),
        };
        Ok(IntegerExpr { width: bits, op })
    }

    fn bigint_integer_leaf(&mut self, e: &'a Expression<'a>, bits: u32, args: &mut Vec<Operand>) -> R<IntegerExpr> {
        let (rv, ty, repr) = self.expr(e)?;
        let value = self.materialise(rv, ty, repr);
        let low = args.len();
        for index in 0..bits.div_ceil(64) {
            let rv = self.rt_call("ts_bigint_word", vec![value.clone(), int(i64::from(index))], Ty::Num, Repr::Int);
            args.push(self.into_temp(rv, Ty::Num, Repr::Int));
        }
        Ok(IntegerExpr { width: bits, op: IntegerOp::Words { low, high: (bits > 64).then_some(low + 1) } })
    }
}

pub fn truncate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let signed = cx.name() == "asIntN";
    if let Some(Expression::NumericLiteral(width)) = cx.call.arguments.first().and_then(|a| a.as_expression())
        && width.value >= 1.0 && width.value <= 64.0 && width.value.fract() == 0.0
        && let Some(value) = cx.call.arguments.get(1).and_then(|a| a.as_expression())
        && cx.call.arguments.len() == 2
    {
        let bits = width.value as u32;
        let mut args = Vec::new();
        let expr = Box::new(b.bigint_integer(value, bits, &mut args)?);
        let word = b.into_temp(RValue::Integer { expr, args, signed }, Ty::Num, Repr::Int);
        let helper = if signed { "ts_bigint_from_i64" } else { "ts_bigint_from_u64" };
        let rv = b.rt_call(helper, vec![word], Ty::BigInt, Repr::F64);
        return Ok((rv, Ty::BigInt, Repr::F64));
    }
    let args = b.args_as(cx.call, &[Ty::Num, Ty::BigInt], &[Repr::F64, Repr::F64])?;
    let helper = if signed { "ts_bigint_as_int_n" } else { "ts_bigint_as_uint_n" };
    let rv = b.rt_call(helper, args.into_iter().take(2).collect(), Ty::BigInt, Repr::F64);
    Ok((rv, Ty::BigInt, Repr::F64))
}
