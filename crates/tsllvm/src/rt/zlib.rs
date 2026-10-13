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
    // The two doubles after `wrap` are `level` and `maxOutputLength`, a NaN
    // being one the program did not write. An option outside node's range is
    // raised by the first and is a rejection from the second, which answers a
    // promise and so has nothing to raise.
    //
    // The last argument is `ts_num_to_str`'s address from a call that wrote
    // options and null from one that wrote none. Naming it in the runtime
    // instead would link the tables that write a double into every program
    // reaching these, 16,380 bytes measured, for the number in an error
    // message that only a written option can make anything but whole.
    rt("ts_zlib_sync", "ptr", &["ptr", "double", "double", "double", "i32", "ptr"], Flag::NONE),
    rt("ts_zlib_async", "ptr", &["ptr", "double", "double", "double", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::LOOP)),

    // The streaming half, which is the same object in either direction: what
    // may be asked of a deflater and an inflater is one list.
    rt("ts_zlib_new", "ptr", &["double", "double", "i32", "ptr"], Flag::NONE),
    rt("ts_zlib_write", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_zlib_flush", "ptr", &["ptr"], Flag::NONE),
    rt("ts_zlib_end", "ptr", &["ptr"], Flag::NONE),
    rt("ts_zlib_ended", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_zlib_bytes_written", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_zlib_bytes_read", "double", &["ptr"], Flag::NOUNWIND),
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
];
