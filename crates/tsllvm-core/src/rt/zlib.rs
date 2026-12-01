//! `node:zlib`, over the portable half of zlib-ng.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // A whole transform, on the calling thread or the pool's: the mode, then
    // the window bits, level, memory level, strategy, `chunkSize` and
    // `maxOutputLength` as `lib/node/zlib.ts` has already held them to node's
    // ranges, and the last as JavaScript writes it. The first can raise: data
    // that is not what it claims to be is an `Error` where it is written.
    rt("ts_zlib_sync", "ptr",
       &["ptr", "double", "double", "double", "double", "double", "double", "double", "ptr"],
       Flag::NONE),
    rt("ts_zlib_async", "ptr",
       &["ptr", "double", "double", "double", "double", "double", "double", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),

    // The engine, node's `binding.Zlib`. A write's bounds are checked first,
    // which is a `RangeError` and so unwinds.
    rt("ts_zlib_open", "ptr", &["double", "double", "double", "double", "double", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_zlib_write", "i32",
       &["ptr", "double", "ptr", "double", "double", "ptr", "double", "double"], Flag::NONE),
    rt("ts_zlib_avail_in", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_zlib_avail_out", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_zlib_error", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_zlib_reset", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_zlib_params", "i32", &["ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_zlib_close", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_zlib_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_zlib_drop", "void", &["ptr"], Flag::NOUNWIND),

    // The two checksums, which node exposes and a program checking a gzip
    // member by hand needs.
    rt("ts_zlib_crc32", "double", &["double", "ptr"], Flag::NOUNWIND),
    rt("ts_zlib_adler32", "double", &["double", "ptr"], Flag::NOUNWIND),
    // The Compression Streams standard, which is this file's persistent
    // stream behind the transform `runtime/stream.c` already has. Both
    // arguments are settled at the call: the format is a string literal there,
    // so a name neither class has is a compile error naming it.
    rt("ts_compression_stream_new", "ptr", &["i32", "i32"], Flag::NOUNWIND),
    rt("ts_compression_format", "i32", &["ptr", "i32"], Flag::NONE),
];
