//! `node:zlib`, over the portable half of zlib-ng.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The one-shot, both ways round. `wrap` is which framing it carries and
    // `deflating` which direction it goes, so one helper is node's six
    // synchronous names and one is its six callback ones.
    //
    // The synchronous half runs on the calling thread, which is what
    // synchronous means, and can raise: data that is not what it claims to be
    // is an `Error` where it is written.
    //
    // The six doubles after `wrap` are the options in the order node reads
    // them, a NaN being one the program did not write: `level`, `chunkSize`,
    // `maxOutputLength`, `highWaterMark` and each half's own. One outside
    // node's range is raised by the first and is a rejection from the second,
    // which answers a promise and so has nothing to raise.
    //
    // The last argument is `ts_num_to_str`'s address from a call that wrote
    // options and null from one that wrote none. Naming it in the runtime
    // instead would link the tables that write a double into every program
    // reaching these, 16,380 bytes measured, for the number in an error
    // message that only a written option can make anything but whole.
    rt("ts_zlib_sync", "ptr",
       &["ptr", "double", "double", "double", "double", "double", "double", "double", "i32", "ptr"],
       Flag::NONE),
    rt("ts_zlib_async", "ptr",
       &["ptr", "double", "double", "double", "double", "double", "double", "double", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),

    // The streaming half, which is node's `Transform` in either direction:
    // the object is a duplex, counted and listened to through
    // `rt/nodestream.rs`, and what is here is what only a zlib stream has.
    // The doubles are the framing and then the same six options.
    rt("ts_zlib_new", "ptr",
       &["double", "double", "double", "double", "double", "double", "double", "i32", "ptr"],
       Flag::NONE),
    rt("ts_zlib_flush", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_zlib_bytes_written", "double", &["ptr"], Flag::NOUNWIND),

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
