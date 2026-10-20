//! `node:zlib`, over the portable half of zlib-ng.
//!
//! Node has six algorithms and three shapes of each: `gzipSync`, `gzip` with a
//! callback, and `createGzip` as a stream. Underneath there are two operations
//! and two parameters, so that is what the runtime takes: which framing the
//! bytes carry and which direction the transform goes. Every name below is
//! that one call with the constants filled in, which is why there are three
//! helpers here rather than eighteen.
//!
//! Brotli and zstd are not among them, and the refusal is a measurement rather
//! than a shrug. zlib-ng is deflate and its framings; each of the other two is
//! a second library carrying a second format, and built on this machine the way
//! everything under `runtime/vendor/` is built, brotli's encoder and decoder
//! come to 963,824 bytes over 35 translation units and zstd's to 583,296 over
//! 26 plus a file of x86-64 assembly. zlib-ng costs a program 65,000 bytes: a
//! `node:zlib` program is 109,080 against a 44,080-byte floor. So brotli is
//! about fifteen zlib-ngs and zstd about nine, for formats nothing in this
//! project's own path speaks; `runtime/vendor/NOTICE` is where a change of mind
//! would have to argue with those numbers.
//!
//! A `brotliCompressSync` that answered a gzip stream would be the divergence
//! this project exists to refuse, so each name says what it is instead.
//!
//! The measurement that chose zlib-ng over zlib is in `runtime/vendor/NOTICE`:
//! on 4 MB of HTTP-shaped text at level 6, 84.4 MB/s deflating against 64.2 and
//! 2,537 MB/s inflating against 1,155, at the same ratio.

use std::sync::Arc;
use super::*;
use super::nodestream::pipe_ty;

/// What the two families would cost, said once because six lines say it.
const BROTLI: &str = "brotli is a second library and a second format. Measured \
     on this machine, its encoder and decoder are 963,824 bytes linked over 35 \
     translation units, which is about fifteen times what zlib-ng costs a \
     program here (65,000 bytes, a whole `node:zlib` program being 109,080 \
     against a 44,080-byte floor). `gzipSync` is the one this build has";

const ZSTD: &str = "zstd is a second library and a second format. Measured on \
     this machine, compress and decompress are 583,296 bytes linked over 26 \
     translation units plus one file of x86-64 assembly, which is about nine \
     times what zlib-ng costs a program here. `gzipSync` is the one this build \
     has";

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

        // The streaming half, which is node's: each of these is a
        // `Transform`, written into and read out of, with the library called
        // on the threadpool a step at a time.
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

        // Brotli and zstd, each a second library with a second format, and each
        // measured before being refused. The sizes are in the module docstring
        // above and in `runtime/vendor/NOTICE`: brotli is roughly fifteen times
        // what zlib-ng costs a program and zstd nine, for two formats nothing
        // in this project's own path speaks.
        //
        // A name here that answered a deflate stream instead would be the
        // divergence this project exists to refuse, so each says what it is.
        opt1 brotliCompressSync(Bytes, Opts) -> Buffer = Lower::Refused(BROTLI);
        opt1 brotliDecompressSync(Bytes, Opts) -> Buffer = Lower::Refused(BROTLI);
        opt0 createBrotliCompress(Opts) -> _ = Lower::Refused(BROTLI);
        opt0 createBrotliDecompress(Opts) -> _ = Lower::Refused(BROTLI);
        opt1 zstdCompressSync(Bytes, Opts) -> Buffer = Lower::Refused(ZSTD);
        opt1 zstdDecompressSync(Bytes, Opts) -> Buffer = Lower::Refused(ZSTD);
    }

    // node's zlib stream, which is a `Transform`: a `Writable` that bytes go
    // into and a `Readable` they come out of, under one name. Both halves are
    // the ones `node:stream` already has, so this surface is their members
    // again over an object that holds one of each.
    "Zlib.prototype" {
        fn on(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn once(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn off(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn addListener(Str, Str) -> Self = Lower::Custom(crate::build::lower::event::on);
        fn removeListener(Str, Str) -> Self =
            Lower::Custom(crate::build::lower::event::on);

        // Whether the caller may keep writing without waiting for `drain`,
        // which is decided by `writableHighWaterMark` and not by whether the
        // bytes have been through the library.
        fn write(Bytes) -> Bool = Lower::Rt("ts_duplex_write", &[Recv, At(0)]);
        // Nothing more is coming: what the library held back is flushed, the
        // trailer written, and `finish` and then `end` follow.
        opt0 end(Bytes) -> Void = Lower::Rt("ts_duplex_end", &[Recv, AtOr(0, Lit::Undef)]);
        // Both halves at once. With an error the stream has failed: `error`
        // and then `close` a tick later, and a `for await` over it rejects.
        opt0 destroy(Error) -> Void =
            Lower::Rt("ts_duplex_destroy", &[Recv, AtOr(0, Lit::Undef)]);
        // node's older name for a `destroy` with nothing to say.
        fn close() -> Void = Lower::Rt("ts_duplex_destroy", &[Recv, Const(Lit::Undef)]);
        fn pause() -> Void = Lower::Rt("ts_duplex_pause", &[Recv]);
        fn resume() -> Void = Lower::Rt("ts_duplex_resume", &[Recv]);
        fn pipe(_) -> _ from pipe_ty =
            Lower::Custom(crate::build::lower::stream::node_pipe);
        // Everything held back so far, without ending the stream: a write of
        // nothing under `Z_FULL_FLUSH`, whose callback runs once it has gone
        // through. node takes a flush kind first and this takes the default.
        opt0 flush((Fn() -> Void)) -> Void =
            Lower::Rt("ts_zlib_flush", &[Recv, AtOr(0, Lit::Undef)]);
        // How many bytes the library has been handed, which trails what was
        // written by whatever is still waiting its turn.
        prop bytesWritten() -> Num = Lower::Rt("ts_zlib_bytes_written", &[Recv]);
        // node's deprecated name for the same number.
        prop bytesRead() -> Num = Lower::Rt("ts_zlib_bytes_written", &[Recv]);
        prop destroyed() -> Bool = Lower::Rt("ts_duplex_destroyed", &[Recv]);
        // Both change a stream that is already running, and neither is built.
        fn params(Num, Num, (Fn() -> Void)) -> Void = Lower::Todo;
        fn reset() -> Void = Lower::Todo;
        fn setEncoding(Str) -> Void = Lower::Refused(
            "this changes what a chunk is, from a `Buffer` to a string, after \
             the type of one has been decided; read the stream as bytes and \
             decode them",
        );
    }
}

/// One of node's options that this build reads, in the order node reads them
/// and the runtime takes them.
///
/// The rest of node's are the window, the memory level, the strategy and the
/// dictionary, and each of those changes the bytes, so accepting one and
/// ignoring it would be the divergence rather than the gap.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ZlibOption {
    /// How hard a deflater works. An inflater takes it too and holds it to
    /// the same range, which is node's.
    Level,
    /// How long the buffer a stream's library call answers into is, which is
    /// what decides how long each chunk it hands on is.
    ChunkSize,
    /// The most bytes a whole answer may be. A stream holds it to its range
    /// and is bounded by nothing, which is node's.
    MaxOutputLength,
    /// The three marks a `Transform` buffers to: both halves', and each one's
    /// own where the first was not written.
    HighWaterMark,
    ReadableHighWaterMark,
    WritableHighWaterMark,
}

impl ZlibOption {
    /// Whether node's own typings declare it on `ZlibOptions`.
    fn declared(self) -> bool {
        matches!(self, ZlibOption::Level | ZlibOption::ChunkSize | ZlibOption::MaxOutputLength)
    }
}

/// node's name for each. The one list: the type rule below asks it about
/// every field of the object's layout and `build/lower/zlib.rs` about every
/// property written there, so a name one half took and the other refused has
/// nowhere to be written.
///
/// Every name reads all six. A one-shot is node building the stream and
/// running it to the end, so it holds the stream's own options to their
/// ranges, and a program that sizes its chunks for both shapes writes one
/// object.
const OPTIONS: &[(&str, ZlibOption)] = &[
    ("level", ZlibOption::Level),
    ("chunkSize", ZlibOption::ChunkSize),
    ("maxOutputLength", ZlibOption::MaxOutputLength),
    ("highWaterMark", ZlibOption::HighWaterMark),
    ("readableHighWaterMark", ZlibOption::ReadableHighWaterMark),
    ("writableHighWaterMark", ZlibOption::WritableHighWaterMark),
];

/// The option `member` reads under `name`, or the refusal naming both.
pub fn option(member: &str, name: &str) -> Result<ZlibOption, String> {
    if let Some((_, o)) = OPTIONS.iter().find(|(n, _)| *n == name) {
        return Ok(*o);
    }
    let reads: Vec<String> = OPTIONS.iter().map(|(n, _)| format!("`{n}`")).collect();
    Err(format!(
        "`{member}` here reads {}, and this object has a `{name}`: the window, the memory \
         level and the strategy each change the bytes, so one that was accepted and ignored \
         would be a wrong answer",
        reads.join(", ")
    ))
}

/// The options object at argument `at`, each field held to the list above.
///
/// Every one of them is a number, and `undefined` beside it is node's own way
/// of writing the default. `null` is not: node throws on one, so it is refused
/// here where the type already says it can arrive.
fn check_options(r: &dyn Ret, at: usize) -> Result<(), String> {
    let member = r.member();
    let Some(arg) = r.args().get(at) else { return Ok(()) };
    let (fields, asserted) = match (r.written_fields(at), arg.inner()) {
        (Some(written), _) => (written, true),
        (None, Ty::Shape(i)) => (r.fields_of(*i), false),
        (None, _) => {
            return Err(format!(
                "`{member}` takes its options as an object written out at the call, \
                 as `{{ level: 9 }}`, and this is a `{}`",
                r.show(arg)
            ));
        }
    };
    for f in fields {
        let read = option(member, &f.name)?;
        // An object literal handed over as it is gets `tsc`'s check for a
        // property its parameter does not declare, and node's `ZlibOptions`
        // declares none of the marks: they are its `Transform`'s. A program
        // that sizes one writes the object under an assertion, which is what
        // `tsc` asks of it too.
        if !asserted && !read.declared() {
            return Err(format!(
                "Object literal may only specify known properties, and '{}' does not exist in \
                 type 'ZlibOptions'",
                f.name
            ));
        }
        let number = f.ty.inner().is_num() || f.ty.inner() == &Ty::Undef;
        if !number || f.ty.nullish().is_some_and(|n| n.null) {
            return Err(format!(
                "`{member}`'s `{}` is a number, and this is a `{}`",
                f.name,
                r.show(&f.ty)
            ));
        }
    }
    Ok(())
}

fn buffer_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    check_options(r, 1)?;
    Ok(Ty::TypedArray(crate::ty::Prim::U8B))
}

fn promise_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    check_options(r, 1)?;
    Ok(Ty::Promise(Arc::new(Ty::TypedArray(crate::ty::Prim::U8B))))
}

fn stream_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    check_options(r, 0)?;
    Ok(Ty::Zlib)
}
