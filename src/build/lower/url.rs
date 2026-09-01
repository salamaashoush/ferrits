//! `url`.

use super::super::*;
use super::Cx;

/// The value and the name of every pair, in order, which is the
/// two snapshots walked together. The callback takes them that way
/// round, which is the standard's order and the opposite of the
/// one a reader expects.
/// `forEach` over a query: the value and the name of every pair, in
/// that order, which is the standard's and the opposite of the one a
/// reader expects.
pub fn for_each<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (c, _, _, m_span) = (cx.call, cx.ty.clone(), cx.repr, cx.span);
            let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
                return err(b.file, m_span, "`forEach` needs a callback");
            };
            let (frv, fty, fr) = b.expr(arg)?;
            let cb = b.materialise(frv, fty, fr);
            let arr_ty = Ty::Array(Box::new(Ty::Str));
            let krv =
                b.rt_call("ts_params_keys", vec![recv.clone()], arr_ty.clone(), Repr::F64);
            let keys = b.materialise(krv, arr_ty.clone(), Repr::F64);
            let vrv = b.rt_call("ts_params_values", vec![recv], arr_ty.clone(), Repr::F64);
            let vals = b.materialise(vrv, arr_ty, Repr::F64);
            let (Some(kbase), Some(vbase)) = (keys.local(), vals.local()) else {
                return err(b.file, m_span, "`forEach` on this expression is not supported yet in the MIR builder");
            };
            let len = b.into_temp(RValue::Len(keys), Ty::Num, Repr::Int);
            let idx = b.body.new_temp(Ty::Num, Repr::Int);
            b.emit(StmtKind::Assign(
                Place::Local(idx),
                RValue::Use(Operand::Const(Const::Int(0))),
            ));
            let head = b.fresh();
            let body_b = b.fresh();
            let exit = b.fresh();
            b.terminate(Term::Goto(head));
            b.start(head);
            let more = b.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            );
            b.terminate(Term::If { cond: more, then: body_b, else_: exit });
            b.start(body_b);
            let at = || Box::new(Operand::Copy(Place::Local(idx)));
            let kv = b.into_temp(
                RValue::Load(Place::Index { base: kbase, index: at() }),
                Ty::Str,
                Repr::F64,
            );
            let vv = b.into_temp(
                RValue::Load(Place::Index { base: vbase, index: at() }),
                Ty::Str,
                Repr::F64,
            );
            let call = b.indirect_call(
                Callee::Closure(cb),
                vec![vv, kv],
                Ty::Void,
                Repr::F64,
            );
            b.emit(StmtKind::Eval(call));
            b.emit(StmtKind::Assign(
                Place::Local(idx),
                RValue::Binary(
                    BinOp::Add,
                    Operand::Copy(Place::Local(idx)),
                    Operand::Const(Const::Int(1)),
                ),
            ));
            b.terminate(Term::Goto(head));
            b.start(exit);
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
}

/// The three snapshots of a query, which are two arrays and the
/// zip of them: `entries` needs the tuple layout and the other two
/// are the arrays behind an iterator.
/// `keys`, `values` and `entries` over a query.
///
/// The pairs are two snapshots walked together, because the runtime holds
/// the two halves apart and a tuple is a layout it knows nothing about.
pub fn iterate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (_, ty, repr, m_span) = (cx.call, cx.ty.clone(), cx.repr, cx.span);
    let prop = cx.name();
        let arr = if prop == "entries" {
            let pair = Ty::Tuple(vec![Ty::Str, Ty::Str]);
            let arr_ty = Ty::Array(Box::new(pair));
            let rv = b.zip_entries(
                recv,
                "ts_params_keys",
                "ts_params_values",
                &Ty::Str,
                &Ty::Str,
                m_span,
            )?;
            b.materialise(rv, arr_ty, Repr::F64)
        } else {
            let helper =
                if prop == "keys" { "ts_params_keys" } else { "ts_params_values" };
            let arr_ty = Ty::Array(Box::new(Ty::Str));
            let rv = b.rt_call(helper, vec![recv], arr_ty.clone(), Repr::F64);
            b.materialise(rv, arr_ty, Repr::F64)
        };
        let rv = b.rt_call("ts_iter_new", vec![arr], ty.clone(), repr);
        Ok((rv, ty, repr))
}

/// `fileURLToPath`, whose argument is a string or a `URL`.
///
/// A `URL` is turned into its `href` here rather than in the runtime, because
/// the helper reads one string and the two spellings are the same URL: what
/// crosses is the serialisation either way.
pub fn file_url_to_path<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`fileURLToPath` needs a URL");
    };
    let (rv, ty, repr) = b.expr(e)?;
    let o = b.materialise(rv, ty.clone(), repr);
    let text = match ty.inner() {
        Ty::Url => {
            let rv = b.rt_call("ts_url_href", vec![o], Ty::Str, Repr::F64);
            b.into_temp(rv, Ty::Str, Repr::F64)
        }
        _ => o,
    };
    let rv = b.rt_call("ts_file_url_to_path", vec![text], Ty::Str, cx.repr);
    Ok((rv, Ty::Str, cx.repr))
}
