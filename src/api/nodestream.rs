//! `node:stream`'s own `Readable`, which is the adapter over a web stream
//! rather than a second machinery.
//!
//! What the shape adds is node's rule that a `data` listener starts the flow.
//! A `ReadableStream` is read when a reader asks and not before; a `Readable`
//! is read as soon as somebody is listening, which is what makes
//! `rs.on("data", ...)` work at all and what `pause` and `resume` turn off and
//! on. Underneath both are the same queue, the same appetite reaching the same
//! source, and the same pair `for await` steps.
//!
//! `Readable.toWeb`, which is how node hands the same bytes to a reader or a
//! `pipeTo`, is not here: it is a static on a class rather than a method on a
//! value, and the writable half it pairs with is not built either.
//!
//! `setEncoding` is refused rather than built. It changes what a chunk *is*,
//! from a `Buffer` to a string, at run time; that is a result type here and
//! not an option, which is the same refusal `readFileSync` makes about an
//! encoding that was not written at the call.

use super::*;

members! {
    "stream.Readable.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self =
            Lower::Custom(crate::build::lower::event::on);

        // Node answers `this` from all three and this answers nothing, which
        // is what `net.Socket.destroy` already does: a chain off one of these
        // is a compile error naming it rather than a reference nobody counted.
        fn pause() -> Void = Lower::Rt("ts_readable_pause", &[Recv]);
        fn resume() -> Void = Lower::Rt("ts_readable_resume", &[Recv]);
        // The consumer giving up. The stream underneath is cancelled, so the
        // descriptor goes back now rather than when the last reference does,
        // and `close` fires where `end` does not: the stream was destroyed
        // rather than read to the end.
        fn destroy() -> Void = Lower::Rt("ts_readable_destroy", &[Recv]);

        // `pipe` is `pipeTo` on the two web halves: the reads and the writes
        // are already paced against each other there, and the destination is
        // ended when the source runs out, which is node's default. It answers
        // the destination, which is what makes `a.pipe(b).pipe(c)` a chain.
        fn pipe((Writable<Buffer>)) -> _ from pipe_ty =
            Lower::Custom(crate::build::lower::stream::node_pipe);

        fn setEncoding(Str) -> Void = Lower::Refused(
            "this changes what a chunk is, from a `Buffer` to a string, after \
             the type of one has been decided; read the stream as bytes and \
             decode them, or ask `fs.readFile` for a string",
        );
    }

    "stream.Writable.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self =
            Lower::Custom(crate::build::lower::event::on);

        // Whether the caller may keep writing without waiting for `drain`,
        // which is node's answer and `net.Socket.write`'s rather than whether
        // the bytes have gone. The mark is 16384 because node's is, and it is
        // what decides this.
        fn write(Buffer) -> Bool =
            Lower::Rt("ts_node_writable_write", &[Recv, At(0)]);
        // Nothing more is coming. `finish` fires once what was asked for has
        // gone, and `close` after it, which is node's order.
        fn end() -> Void = Lower::Rt("ts_node_writable_end", &[Recv]);
        fn destroy() -> Void = Lower::Rt("ts_node_writable_destroy", &[Recv]);
    }
}

/// `rs.pipe(ws)`, which answers the destination rather than the source: that
/// is what makes `a.pipe(b).pipe(c)` a chain, and it is not a type the
/// receiver can say.
fn pipe_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first() {
        Some(t) if matches!(t.inner(), Ty::Writable(_)) => Ok(t.clone()),
        Some(t) => Err(format!("`pipe` needs a writable stream, got `{t}`")),
        None => Err("`pipe` needs somewhere to write".into()),
    }
}
