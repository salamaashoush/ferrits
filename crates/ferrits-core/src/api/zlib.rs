//! The binding under `node:zlib`, which is `lib/node/zlib.ts` and reaches this
//! as `ferrits:internal/zlib`: node's `internalBinding("zlib")`, over the
//! portable half of zlib-ng.
//!
//! Node has six algorithms and three shapes of each: `gzipSync`, `gzip` with a
//! callback, and `createGzip` as a stream. The stream is node's own
//! `lib/zlib.js` in TypeScript over an engine handle, `Zlib` here, written into
//! a step at a time exactly as node writes its `binding.Zlib`. The two
//! whole-input shapes are one call each over the input in one go, which answers
//! what node's stream-shaped loop answers in fewer steps.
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

use super::*;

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

members! {
    "zlib" {
        // `new binding.Zlib(mode)` and its `init` in one: node's mode number,
        // then the window bits, level, memory level and strategy already held
        // to node's ranges, the dictionary (empty for none) and whether bytes
        // after the end are refused.
        fn open(Num, Num, Num, Num, Num, Bytes, Bool) -> Zlib =
            Lower::Rt("ts_zlib_open", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);

        // The whole input in one call, on this thread or on the pool's: the
        // mode, window bits, level, memory level, strategy, `chunkSize` and
        // `maxOutputLength`, and the last as JavaScript writes it for the
        // error that names it.
        fn wholeSync(Bytes, Num, Num, Num, Num, Num, Num, Num, Str) -> Buffer = Lower::Rt(
            "ts_zlib_sync",
            &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8)],
        );
        fn whole(Bytes, Num, Num, Num, Num, Num, Num, Num, Str) -> (Promise<Buffer>) = Lower::Rt(
            "ts_zlib_async",
            &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8)],
        );

        // The checksum node exposes, whose seed is the caller's so that a sum
        // over several chunks is the same call again.
        fn crc32(Bytes, Num) -> Num = Lower::Rt("ts_zlib_crc32", &[At(1), At(0)]);
        // The other one zlib computes, which node does not export. The surface
        // may exceed node's; a program that writes this does not run there.
        opt1 adler32(Bytes, Num) -> Num =
            Lower::Rt("ts_zlib_adler32", &[AtOr(1, F(1.0)), At(0)]);

        // Brotli and zstd, each a second library with a second format, and each
        // measured before being refused. The sizes are in the module docstring
        // above and in `runtime/vendor/NOTICE`: brotli is roughly fifteen times
        // what zlib-ng costs a program and zstd nine, for two formats nothing
        // in this project's own path speaks.
        //
        // A name here that answered a deflate stream instead would be the
        // divergence this project exists to refuse, so each says what it is.
        opt1 brotliCompressSync(Bytes, _) -> Buffer = Lower::Refused(BROTLI);
        opt1 brotliDecompressSync(Bytes, _) -> Buffer = Lower::Refused(BROTLI);
        opt1 brotliCompress(Bytes, _) -> Void = Lower::Refused(BROTLI);
        opt1 brotliDecompress(Bytes, _) -> Void = Lower::Refused(BROTLI);
        opt0 createBrotliCompress(_) -> _ = Lower::Refused(BROTLI);
        opt0 createBrotliDecompress(_) -> _ = Lower::Refused(BROTLI);
        opt1 zstdCompressSync(Bytes, _) -> Buffer = Lower::Refused(ZSTD);
        opt1 zstdDecompressSync(Bytes, _) -> Buffer = Lower::Refused(ZSTD);
        opt1 zstdCompress(Bytes, _) -> Void = Lower::Refused(ZSTD);
        opt1 zstdDecompress(Bytes, _) -> Void = Lower::Refused(ZSTD);
        opt0 createZstdCompress(_) -> _ = Lower::Refused(ZSTD);
        opt0 createZstdDecompress(_) -> _ = Lower::Refused(ZSTD);
    }

    // node's `binding.Zlib`: a write of a run of input into a run of an
    // output buffer, answered by whether it went through and then by how
    // much of each side is left.
    "ZlibHandle.prototype" {
        fn write(Num, Bytes, Num, Num, Bytes, Num, Num) -> Bool =
            Lower::Rt("ts_zlib_write", &[Recv, At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        prop availInAfter() -> Num = Lower::Rt("ts_zlib_avail_in", &[Recv]);
        prop availOutAfter() -> Num = Lower::Rt("ts_zlib_avail_out", &[Recv]);
        // Why the last step failed, as the `Error` node's `onerror` makes of
        // it: the words, zlib's status as `errno` and its name as `code`.
        prop error() -> Error = Lower::Rt("ts_zlib_error", &[Recv]);
        fn reset() -> Bool = Lower::Rt("ts_zlib_reset", &[Recv]);
        fn params(Num, Num) -> Bool = Lower::Rt("ts_zlib_params", &[Recv, At(0), At(1)]);
        fn close() -> Void = Lower::Rt("ts_zlib_close", &[Recv]);
    }
}
