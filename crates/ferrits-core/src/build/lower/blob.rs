//! `Blob.prototype.textStream()` and `Request`/`Response.prototype.textStream()`.
//!
//! Pipes byte streams through a UTF-8 `TextDecoderStream` (`fatal: false`,
//! `ignoreBOM: false`), matching Node 27's behavior.

use std::sync::Arc;
use super::super::*;
use super::Cx;

pub fn text_stream<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let bytes_stream_ty = Ty::ReadableStream(Arc::new(Ty::TypedArray(crate::ty::Prim::U8)));
    let raw = b.rt_call("ts_blob_stream", vec![recv], bytes_stream_ty.clone(), Repr::F64);
    let raw = b.materialise(raw, bytes_stream_ty, Repr::F64);
    let dec = b.rt_call(
        "ts_decoder_stream_new",
        vec![
            Operand::Const(Const::Undef),
            Operand::Const(Const::Bool(false)),
            Operand::Const(Const::Bool(false)),
        ],
        Ty::TextDecoderStream,
        Repr::F64,
    );
    let dec = b.materialise(dec, Ty::TextDecoderStream, Repr::F64);
    let out = b.rt_call("ts_stream_pipe_through", vec![raw, dec], cx.ty.clone(), cx.repr);
    Ok((out, cx.ty.clone(), cx.repr))
}

/// `Request.prototype.textStream()` and `Response.prototype.textStream()`.
///
/// Returns a UTF-8 `ReadableStream<string>` over the message's body, or an
/// empty closed `ReadableStream<string>` when `body === null`.
pub fn msg_text_stream<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let bytes_stream_ty = Ty::ReadableStream(Arc::new(Ty::TypedArray(crate::ty::Prim::U8)));
    let nullable_stream_ty = bytes_stream_ty.clone().opt_with(crate::ty::Nullish::NULL);
    let maybe_raw = b.rt_call(
        "ts_msg_body_stream",
        vec![recv],
        nullable_stream_ty.clone(),
        Repr::F64,
    );
    let maybe_raw = b.materialise(maybe_raw, nullable_stream_ty, Repr::F64);
    let slot = b.body.new_local(bytes_stream_ty.clone(), Repr::F64, None);
    let is_null = b.materialise(
        RValue::Binary(BinOp::Eq, maybe_raw.clone(), Operand::Const(Const::Null)),
        Ty::Bool,
        Repr::Int,
    );
    let null_bb = b.body.new_block();
    let some_bb = b.body.new_block();
    let join_bb = b.body.new_block();
    b.terminate(Term::If {
        cond: is_null,
        then: null_bb,
        else_: some_bb,
    });

    b.cur = null_bb;
    let empty_arr = b.rt_call(
        "ts_array_new",
        vec![
            Operand::Const(Const::Int(1)),
            Operand::Const(Const::Int(0)),
            Operand::Const(Const::AnyOps(Ty::Str)),
        ],
        Ty::Array(Arc::new(Ty::Str)),
        Repr::F64,
    );
    let empty_arr = b.materialise(empty_arr, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
    let empty_str = Operand::Const(Const::Str(b.intern("")));
    let empty_blob = b.rt_call(
        "ts_blob_from_strings",
        vec![empty_arr, empty_str],
        Ty::Blob,
        Repr::F64,
    );
    let empty_blob = b.materialise(empty_blob, Ty::Blob, Repr::F64);
    let empty_stream = b.rt_call(
        "ts_blob_stream",
        vec![empty_blob],
        bytes_stream_ty,
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(slot), empty_stream));
    b.terminate(Term::Goto(join_bb));

    b.cur = some_bb;
    b.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(maybe_raw)));
    b.terminate(Term::Goto(join_bb));

    b.cur = join_bb;
    let dec = b.rt_call(
        "ts_decoder_stream_new",
        vec![
            Operand::Const(Const::Undef),
            Operand::Const(Const::Bool(false)),
            Operand::Const(Const::Bool(false)),
        ],
        Ty::TextDecoderStream,
        Repr::F64,
    );
    let dec = b.materialise(dec, Ty::TextDecoderStream, Repr::F64);
    let out = b.rt_call(
        "ts_stream_pipe_through",
        vec![Operand::Copy(Place::Local(slot)), dec],
        cx.ty.clone(),
        cx.repr,
    );
    Ok((out, cx.ty.clone(), cx.repr))
}
