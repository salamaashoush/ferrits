//! The two members of a terminal's stream that are not a call with rearranged
//! arguments.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// `getWindowSize()`, which is `[columns, rows]`.
///
/// Built here rather than in C, so that the array is laid out the way the
/// program lays arrays out: a helper handing one back would have to answer
/// doubles whatever representation the program settled on for its numbers, and
/// the two calls it is made of already exist.
pub fn window_size<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let elem_repr = b.elem_r(&Ty::Num);
    let cols = b.rt_call("ts_stdio_columns", vec![recv.clone()], Ty::Num, Repr::F64);
    let cols = b.into_temp(cols, Ty::Num, Repr::F64);
    let rows = b.rt_call("ts_stdio_rows", vec![recv], Ty::Num, Repr::F64);
    let rows = b.into_temp(rows, Ty::Num, Repr::F64);
    let mut items = Vec::new();
    for v in [cols, rows] {
        let (rv, t, r) = b.convert(RValue::Use(v), Ty::Num, Repr::F64, &Ty::Num, elem_repr);
        items.push(b.materialise(rv, t, r));
    }
    Ok((
        RValue::Array { elem: Ty::Num, elem_repr, items, on_stack: false },
        Ty::Array(Arc::new(Ty::Num)),
        Repr::F64,
    ))
}

/// The four cursor movements, which node puts on the stream as well as on
/// `node:readline`.
///
/// The same helpers the module half calls, so a program that reaches for either
/// spelling gets the same escape sequences. Each answers `true`, which is what
/// node's do: they are writes, and a write that has already happened is a write
/// the caller may follow immediately.
pub fn cursor<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let given = cx.call.arguments.len();
    let args = b.args_as(cx.call, &vec![Ty::Num; given], &vec![Repr::F64; given])?;
    let zero = Operand::Const(Const::F64(0f64.to_bits()));
    let call = match cx.name() {
        "cursorTo" => b.rt_call(
            "ts_readline_cursor_to",
            vec![
                recv,
                args.first().cloned().unwrap_or(zero.clone()),
                args.get(1).cloned().unwrap_or(zero),
                Operand::Const(Const::Bool(given > 1)),
            ],
            Ty::Void,
            Repr::Int,
        ),
        "moveCursor" => b.rt_call(
            "ts_readline_move_cursor",
            vec![
                recv,
                args.first().cloned().unwrap_or(zero.clone()),
                args.get(1).cloned().unwrap_or(zero),
            ],
            Ty::Void,
            Repr::Int,
        ),
        "clearLine" => b.rt_call(
            "ts_readline_clear_line",
            vec![recv, args.first().cloned().unwrap_or(zero)],
            Ty::Void,
            Repr::Int,
        ),
        _ => b.rt_call("ts_readline_clear_screen_down", vec![recv], Ty::Void, Repr::Int),
    };
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
}
