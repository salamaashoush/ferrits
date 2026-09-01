//! `node:zlib`, over the portable half of zlib-ng.
//!
//! Node has six algorithms and three shapes of each: `gzipSync`, `gzip` with a
//! callback, and `createGzip` as a stream. Underneath there are two operations
//! and two parameters, so that is what the runtime takes: which framing the
//! bytes carry and which direction the transform goes. Every name below is
//! that one call with the constants filled in, which is why there are three
//! helpers here rather than eighteen.
//!
//! Brotli is not among them. zlib-ng is deflate and its framings; brotli is a
//! second library with a second format, and a `brotliCompressSync` that
//! answered a gzip stream would be the divergence this project exists to
//! refuse. It is declared and refused by name.
//!
//! The measurement that chose zlib-ng over zlib is in `runtime/vendor/NOTICE`:
//! on 4 MB of HTTP-shaped text at level 6, 84.4 MB/s deflating against 64.2 and
//! 2,537 MB/s inflating against 1,155, at the same ratio.

use super::*;

/// The three lowerings, named once because eighteen lines name them.
const SYNC: Lower = Lower::Custom(crate::build::lower::zlib::sync);
const ASYNC: Lower = Lower::Custom(crate::build::lower::zlib::asynchronous);
const MAKE: Lower = Lower::Custom(crate::build::lower::zlib::make);

members! {
    "zlib" {
        // Node takes its options as an object and so does this: `{ level: 9 }`,
        // read at the call because the runtime wants a number and a shape is
        // interned per program. One lowering serves all eighteen names, which
        // is what `cx.name()` is for; the constants come from the name.
        opt1 gzipSync(Bytes, Opts) -> _ from buffer_ty = SYNC;
        opt1 gunzipSync(Bytes, Opts) -> _ from buffer_ty = SYNC;
        opt1 deflateSync(Bytes, Opts) -> _ from buffer_ty = SYNC;
        opt1 inflateSync(Bytes, Opts) -> _ from buffer_ty = SYNC;
        opt1 deflateRawSync(Bytes, Opts) -> _ from buffer_ty = SYNC;
        opt1 inflateRawSync(Bytes, Opts) -> _ from buffer_ty = SYNC;

        // Node spells these with a callback; here they answer a promise, which
        // is the split `fs` and `fs/promises` already draw. It needs no second
        // module because node has no promise-returning zlib whose names this
        // would have to keep compatible with.
        //
        // A megabyte at level 6 is about twelve milliseconds of processor
        // time, so these go to the threadpool rather than stalling the loop.
        opt1 gzip(Bytes, Opts) -> _ from promise_ty = ASYNC;
        opt1 gunzip(Bytes, Opts) -> _ from promise_ty = ASYNC;
        opt1 deflate(Bytes, Opts) -> _ from promise_ty = ASYNC;
        opt1 inflate(Bytes, Opts) -> _ from promise_ty = ASYNC;
        opt1 deflateRaw(Bytes, Opts) -> _ from promise_ty = ASYNC;
        opt1 inflateRaw(Bytes, Opts) -> _ from promise_ty = ASYNC;

        // The streaming half. Node's are `Transform` streams and these are
        // objects fed a chunk at a time, which is the same difference
        // `net/promises` draws against `net`: what comes back is the bytes
        // rather than an event carrying them.
        opt0 createGzip(Opts) -> _ from stream_ty = MAKE;
        opt0 createGunzip(Opts) -> _ from stream_ty = MAKE;
        opt0 createDeflate(Opts) -> _ from stream_ty = MAKE;
        opt0 createInflate(Opts) -> _ from stream_ty = MAKE;
        opt0 createDeflateRaw(Opts) -> _ from stream_ty = MAKE;
        opt0 createInflateRaw(Opts) -> _ from stream_ty = MAKE;

        // The checksum node exposes, whose seed is the caller's so that a sum
        // over several chunks is the same call again.
        opt1 crc32(Bytes, Num) -> Num =
            Lower::Rt("ts_zlib_crc32", &[AtOr(1, F(0.0)), At(0)]);
        // The other one zlib computes, which node does not export. The surface
        // may exceed node's; a program that writes this does not run there.
        opt1 adler32(Bytes, Num) -> Num =
            Lower::Rt("ts_zlib_adler32", &[AtOr(1, F(1.0)), At(0)]);

        // `unzip`, which reads either framing by looking at the first bytes.
        // The library does the looking, so this is the same three helpers with
        // a fourth window value; it inflates only, there being no such thing
        // as compressing to a framing that has not been chosen.
        opt1 unzipSync(Bytes, Opts) -> _ from buffer_ty = SYNC;
        opt1 unzip(Bytes, Opts) -> _ from promise_ty = ASYNC;
        opt0 createUnzip(Opts) -> _ from stream_ty = MAKE;

        // Declared and not built. Brotli and zstd are each a second library
        // with a second format, and a name that answered a deflate stream
        // instead would be a divergence rather than a gap.
        opt1 brotliCompressSync(Bytes, Opts) -> Buffer = Lower::Todo;
        opt1 brotliDecompressSync(Bytes, Opts) -> Buffer = Lower::Todo;
        opt0 createBrotliCompress(Opts) -> _ = Lower::Todo;
        opt0 createBrotliDecompress(Opts) -> _ = Lower::Todo;
        opt1 zstdCompressSync(Bytes, Opts) -> Buffer = Lower::Todo;
        opt1 zstdDecompressSync(Bytes, Opts) -> Buffer = Lower::Todo;
    }

    "Zlib.prototype" {
        // What one chunk produced. Node's stream emits it; this hands it back,
        // because a program that has the bytes is what a promise-shaped API
        // gives instead of an event.
        fn write(Bytes) -> Buffer = Lower::Rt("ts_zlib_write", &[Recv, At(0)]);
        // Everything held back so far, without ending the stream. A compressor
        // holds a partial block for the ratio, and this is how a caller that
        // needs the bytes now says so.
        fn flush() -> Buffer = Lower::Rt("ts_zlib_flush", &[Recv]);
        // Everything held back, plus the trailer. A second call answers
        // nothing rather than throwing, which is what a stream closed twice
        // does everywhere else here.
        fn end() -> Buffer = Lower::Rt("ts_zlib_end", &[Recv]);
        prop ended() -> Bool = Lower::Rt("ts_zlib_ended", &[Recv]);
        // Node's own two names for the same pair, on its streams.
        prop bytesWritten() -> Num = Lower::Rt("ts_zlib_bytes_written", &[Recv]);
        prop bytesRead() -> Num = Lower::Rt("ts_zlib_bytes_read", &[Recv]);
    }
}

/// The options every one of these takes, which is `level` and nothing else
/// yet. The rest of node's are the window, the memory level and the strategy,
/// and each of those changes the bytes, so accepting one and ignoring it would
/// be the divergence rather than the gap.
fn check_options(r: &dyn Ret, at: usize, member: &str) -> Result<(), String> {
    let Some(arg) = r.args().get(at) else { return Ok(()) };
    let Ty::Shape(i) = arg.inner() else {
        return Err(format!(
            "`{member}` takes its options as an object written out at the call, \
             as `{{ level: 9 }}`, and this is a `{arg}`"
        ));
    };
    for f in r.fields_of(*i) {
        if f.name != "level" {
            return Err(format!(
                "`{member}` here reads `level`, and this object has a `{}`: the \
                 window, the memory level and the strategy each change the bytes, \
                 so one that was accepted and ignored would be a wrong answer",
                f.name
            ));
        }
        if f.ty.inner() != &Ty::Num {
            return Err(format!("`level` is a number, and this is a `{}`", f.ty));
        }
    }
    Ok(())
}

fn buffer_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    check_options(r, 1, "this")?;
    Ok(Ty::TypedArray(crate::ty::Prim::U8B))
}

fn promise_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    check_options(r, 1, "this")?;
    Ok(Ty::Promise(Box::new(Ty::TypedArray(crate::ty::Prim::U8B))))
}

fn stream_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    check_options(r, 0, "this")?;
    Ok(Ty::Zlib)
}
