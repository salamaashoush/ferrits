//! The two `fs` members whose options decide which behaviour they are.

use super::super::*;
use super::Cx;

/// `mkdirSync(path, { recursive })`.
///
/// The flag is read at the call rather than passed as a value, because it
/// picks between two behaviours the runtime has: without it node reports
/// `EEXIST` for a path that is already there, and with it every missing parent
/// is made. This used to pass `true` unconditionally, so the first behaviour
/// was unreachable.
pub fn mkdir<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(pe) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`mkdirSync` needs a path");
    };
    let (rv, t, r) = b.expr_as(pe, &Ty::Str, Repr::F64)?;
    let path = b.materialise(rv, t, r);
    let opts = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    let rv = b.rt_call(
        "ts_mkdir",
        vec![path, Operand::Const(Const::Bool(recursive))],
        Ty::Void,
        Repr::Int,
    );
    Ok((rv, Ty::Void, Repr::Int))
}

/// `rmSync(path, { recursive, force })`, whose two flags are read at the call
/// for the same reason: each picks between behaviours rather than being
/// carried into one.
pub fn rm<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(pe) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`rmSync` needs a path");
    };
    let (rv, t, r) = b.expr_as(pe, &Ty::Str, Repr::F64)?;
    let path = b.materialise(rv, t, r);
    let opts = cx.call.arguments.get(1).and_then(|a| a.as_expression());
    let recursive = b.literal_flag(opts, "recursive", cx.span)?;
    let force = b.literal_flag(opts, "force", cx.span)?;
    let rv = b.rt_call(
        "ts_rm",
        vec![
            path,
            Operand::Const(Const::Bool(recursive)),
            Operand::Const(Const::Bool(force)),
        ],
        Ty::Void,
        Repr::Int,
    );
    Ok((rv, Ty::Void, Repr::Int))
}
