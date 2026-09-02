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
//! `Readable.from` and the two `toWeb` are statics rather than methods, so
//! they are surfaces of their own: `import { Readable } from "node:stream"`
//! binds the name to `stream.Readable` and `Readable.from(...)` is a call on
//! it, which is the same shape `crypto.subtle` and `path.posix` have.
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

    // The statics, where `Readable` is a value rather than a type. A program
    // reaches them through `import { Readable } from "node:stream"`, which
    // binds the name to this surface, or through `stream.Readable` after a
    // namespace import; both are the shape `crypto.subtle` already has.
    "stream.Readable" {
        // An array already in memory behind node's shape. Node takes any
        // iterable and pulls it one at a time, which for an array is the same
        // chunks in the same order: the elements exist before the stream does
        // either way, so there is nothing a consumer can tell apart.
        fn from([_]) -> _ from from_ty =
            Lower::Custom(crate::build::lower::stream::readable_from);
        // The web stream that was underneath it all along. Node's chunks come
        // out as a `Uint8Array` here where the `data` listener saw a `Buffer`,
        // which is node's own answer and is what the rule writes.
        fn toWeb(_) -> _ from readable_to_web_ty =
            Lower::Custom(crate::build::lower::stream::readable_to_web);
    }

    "stream.Writable" {
        fn toWeb(_) -> _ from writable_to_web_ty =
            Lower::Custom(crate::build::lower::stream::writable_to_web);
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

/// `Readable.from(xs)`, whose chunk type is the array's element type.
///
/// Every chunk reaches a `data` listener through a pointer, so an element that
/// is not one is refused by name rather than emitted as whatever the low bits
/// of a double happen to be. `null` is refused for the other half of the same
/// reason: a null chunk is how the read half says a stream ended.
fn from_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(t) = r.args().first() else {
        return Err("`Readable.from` needs something to read".into());
    };
    let Ty::Array(el) = t.inner().clone() else {
        return Err(format!(
            "`Readable.from` takes an array, got `{t}`; node also accepts a \
             string, which it reads as one chunk, and `Readable.from([s])` is \
             that written out"
        ));
    };
    if el.is_opt() {
        return Err(format!(
            "`Readable.from` cannot read an array of `{el}`: a chunk that is \
             absent is how a stream says it ended, so one that is a value \
             would end it early"
        ));
    }
    if !el.is_ptr() {
        return Err(format!(
            "`Readable.from` cannot read an array of `{el}`: a chunk reaches a \
             `data` listener through a pointer, and node's own answer for one \
             of these is an object mode this compiler has no representation for"
        ));
    }
    Ok(Ty::Readable(el))
}

/// `Readable.toWeb(rs)`. The chunks are the same bytes and node hands them
/// over as a `Uint8Array` where the `data` listener saw a `Buffer`, so the
/// element is mapped rather than carried across.
fn readable_to_web_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(|t| t.inner().clone()) {
        Some(Ty::Readable(e)) => Ok(Ty::ReadableStream(Box::new(as_web_chunk(*e)))),
        Some(other) => Err(format!("`Readable.toWeb` needs a `Readable`, got `{other}`")),
        None => Err("`Readable.toWeb` needs a stream".into()),
    }
}

fn writable_to_web_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(|t| t.inner().clone()) {
        Some(Ty::Writable(e)) => Ok(Ty::WritableStream(Box::new(as_web_chunk(*e)))),
        Some(other) => Err(format!("`Writable.toWeb` needs a `Writable`, got `{other}`")),
        None => Err("`Writable.toWeb` needs a stream".into()),
    }
}

/// A `Buffer` is node's shape's chunk and a `Uint8Array` is the web one's.
/// Both are the same bytes and the same object; what differs is which
/// prototypes a lookup walks and what `console.log` writes, and node answers
/// the second on this side of the boundary.
fn as_web_chunk(e: Ty) -> Ty {
    match e {
        Ty::TypedArray(crate::ty::Prim::U8B) => Ty::TypedArray(crate::ty::Prim::U8),
        other => other,
    }
}
