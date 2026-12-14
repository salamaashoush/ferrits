use super::*;

#[derive(Clone)]
enum Fact {
    Exact(Operand),
    Truncated(BinOp, Operand, Operand, u32),
}

impl Fact {
    fn reads(&self, local: LocalId) -> bool {
        match self {
            Self::Exact(a) => a.local() == Some(local),
            Self::Truncated(_, a, b, _) => a.local() == Some(local) || b.local() == Some(local),
        }
    }
}

fn fact(value: &Operand, facts: &HashMap<LocalId, Fact>) -> Option<Fact> {
    match value {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => facts.get(l).cloned(),
        Operand::Const(Const::F64(bits)) => {
            let n = f64::from_bits(*bits);
            (n.abs() < 9007199254740992.0 && n.trunc() == n)
                .then_some(Fact::Exact(Operand::Const(Const::Int(n as i64))))
        }
        _ => None,
    }
}

fn infer(rv: &RValue, facts: &HashMap<LocalId, Fact>, widths: &[Option<storage::Width>]) -> Option<Fact> {
    match rv {
        RValue::Use(v) => fact(v, facts),
        RValue::Load(Place::Local(l)) => facts.get(l).cloned(),
        RValue::Cast { op: CastOp::IntToF64, val } => {
            storage::operand(val, widths).filter(|w| w.bits <= 53).map(|_| Fact::Exact(val.clone()))
        }
        RValue::Call { func: Callee::Intrinsic(name, _), args } if name == "llvm.trunc.f64" => {
            args.first().and_then(|v| fact(v, facts))
        }
        RValue::Binary(op @ (BinOp::Div | BinOp::Rem), a, b) => division(*op, a, b, facts, widths),
        RValue::Call { func: Callee::Runtime("ts_num_rem"), args } => {
            let [a, b] = args.as_slice() else { return None };
            division(BinOp::Rem, a, b, facts, widths)
        }
        _ => None,
    }
}

fn division(op: BinOp, a: &Operand, b: &Operand, facts: &HashMap<LocalId, Fact>, widths: &[Option<storage::Width>]) -> Option<Fact> {
    let Fact::Exact(a) = fact(a, facts)? else { return None };
    let Fact::Exact(b) = fact(b, facts)? else { return None };
    // Below 2^53, rounding a/b cannot cross an integer: the distance is
    // at least 1/abs(b), while half an ULP is strictly smaller than that.
    let narrow = [&a, &b].iter().all(|v| storage::operand(v, widths).is_some_and(|w| w.bits + u8::from(!w.signed) <= 32));
    Some(Fact::Truncated(op, a, b, if narrow { 32 } else { 64 }))
}

fn temp(body: &mut Body, rv: RValue, span: oxc_span::Span, out: &mut Vec<Stmt>) -> Operand {
    let l = body.new_local(Ty::Num, Repr::Int, None);
    out.push(Stmt::new(StmtKind::Assign(Place::Local(l), rv), span));
    Operand::Copy(Place::Local(l))
}

fn equals(body: &mut Body, a: Operand, value: i64, span: oxc_span::Span, out: &mut Vec<Stmt>) -> Operand {
    let l = body.new_local(Ty::Bool, Repr::Int, None);
    out.push(Stmt::new(StmtKind::Assign(Place::Local(l),
        RValue::Binary(BinOp::Eq, a, Operand::Const(Const::Int(value)))), span));
    temp(body, RValue::Use(Operand::Copy(Place::Local(l))), span, out)
}

fn convert(body: &mut Body, fact: Fact, span: oxc_span::Span, out: &mut Vec<Stmt>) -> RValue {
    match fact {
        Fact::Exact(v) => RValue::Use(v),
        Fact::Truncated(op, a, b, width) => {
            let zero = equals(body, b.clone(), 0, span, out);
            let (divisor, flip) = if width == 32 || op == BinOp::Rem {
                let negative = equals(body, b.clone(), -1, span, out);
                let twice = temp(body, RValue::Binary(BinOp::Mul, negative.clone(), Operand::Const(Const::Int(2))), span, out);
                let divisor = temp(body, RValue::Binary(BinOp::Add, b, twice), span, out);
                (divisor, Some(negative))
            } else { (b, None) };
            let divisor = temp(body, RValue::Binary(BinOp::Add, divisor, zero.clone()), span, out);
            let word = |low| Box::new(IntegerExpr { width, op: IntegerOp::Words { low, high: None } });
            let mut quotient = temp(body, RValue::Integer {
                expr: Box::new(IntegerExpr { width, op: IntegerOp::Binary(op, word(0), word(1)) }),
                args: vec![a, divisor], signed: true,
            }, span, out);
            // Both exceptional divisors become one: its remainder is exactly
            // the zero required by the integer consumer, without a branch.
            if op == BinOp::Rem { return RValue::Use(quotient); }
            if op == BinOp::Div && let Some(flip) = flip {
                let mask = temp(body, RValue::Binary(BinOp::Sub, Operand::Const(Const::Int(0)), flip), span, out);
                quotient = temp(body, RValue::Binary(BinOp::BitXor, quotient, mask.clone()), span, out);
                quotient = temp(body, RValue::Binary(BinOp::Sub, quotient, mask), span, out);
            }
            let present = temp(body, RValue::Binary(BinOp::Sub, Operand::Const(Const::Int(1)), zero), span, out);
            RValue::Binary(BinOp::Mul, quotient, present)
        }
    }
}

pub(super) fn run(body: &mut Body, returns: &storage::Returns) {
    let has_wrap = body.blocks.iter().any(|block| {
        block.stmts.iter().any(|stmt| {
            matches!(
                &stmt.kind,
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Call { func: Callee::Runtime("ts_f64_wrap_i64"), .. }
                )
            )
        })
    });
    if !has_wrap {
        return;
    }
    let widths = storage::bounds(body, returns);
    for index in 0..body.blocks.len() {
        let mut facts = HashMap::default();
        let mut out = Vec::new();
        for mut stmt in std::mem::take(&mut body.blocks[index].stmts) {
            if let StmtKind::Assign(Place::Local(l), rv) = &mut stmt.kind {
                let decl = &body.locals[*l as usize];
                let next = if decl.ty.is_num() && decl.repr == Repr::F64 && !decl.boxed && !decl.cell {
                    infer(rv, &facts, &widths)
                } else { None };
                if let RValue::Call { func: Callee::Runtime("ts_f64_wrap_i64"), args } = rv
                    && let [arg] = args.as_slice()
                    && let Some(fact) = fact(arg, &facts)
                {
                    *rv = convert(body, fact, stmt.span, &mut out);
                }
                facts.retain(|key, fact| *key != *l && !fact.reads(*l));
                if let Some(next) = next
                    && !next.reads(*l)
                { facts.insert(*l, next); }
            }
            out.push(stmt);
        }
        body.blocks[index].stmts = out;
    }
}
