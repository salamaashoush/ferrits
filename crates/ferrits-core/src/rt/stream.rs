//! The web streams: readable, writable, transform, and the readers, writers and
//! controllers over them.

use super::{Flag, Rt, f, f3, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // A `ReadableStream`. `read` and `read_done` are the pair `for await`
    // lowers to, written for an async generator and reused unchanged; `lock`
    // is the only one that throws, because a second reader is a `TypeError`
    // rather than a value.
    rt("ts_stream_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_read", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_stream_read_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_cancel", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_locked", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_lock", "void", &["ptr"], Flag::LOOP),
    rt("ts_stream_unlock", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The reader, which holds the lock. `get_reader` is the only one that
    // throws: a stream already locked is a `TypeError` rather than a value.
    rt("ts_stream_get_reader", "ptr", &["ptr"], Flag::LOOP),
    // A stream the program produces, and the controller it fills it through.
    // `new_from` calls a `start` the program wrote, which throws out of the
    // constructor. A `pull` that throws does not pass through `read`: it
    // fails the stream, and the read rejects with what it threw. The last
    // argument is which of the callbacks answer a promise.
    rt("ts_stream_new_from", "ptr", &["ptr", "ptr", "ptr", "double", "ptr", "i32"], Flag::LOOP),
    rt("ts_stream_from_array", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_from_iter", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_from_gen", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_from_agen", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_from_stream", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Enqueueing into a stream that is closed and closing one twice are both
    // `TypeError`s the standard names, so neither can claim not to unwind.
    rt("ts_controller_enqueue", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_controller_close", "void", &["ptr"], Flag::LOOP),
    // The reason is an `unknown`, kept as one and handed back as one, so the
    // runtime has to be told that encoding first.
    rt("ts_controller_error", "void", &["ptr", "ptr"], f3(Flag::NOUNWIND, Flag::LOOP, Flag::UNKNOWN)),
    rt("ts_controller_desired", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_read", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_read_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_release", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_cancel", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_closed", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `tee`, which is the one member of the readable side that needs no type
    // of its own: two branches over one source, handed back in an array of two
    // because a tuple is a layout the compiler lays out and the runtime does
    // not know. Locking the source is what makes it throw.
    rt("ts_stream_tee", "ptr", &["ptr"], Flag::LOOP),
    // Both ends of a pipe are locked, so both of these throw for a stream
    // somebody else is already reading or writing.
    rt("ts_stream_pipe_to", "ptr", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_stream_pipe_through", "ptr", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_stream_pipe_into", "void", &["ptr", "ptr"], Flag::LOOP),
    // The writable side. `new_from` calls a `start` the program wrote and the
    // two locking helpers refuse a stream a writer already holds, so those are
    // the three that unwind.
    rt("ts_writable_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_new_from", "ptr", &["ptr", "ptr", "ptr", "ptr", "double", "ptr", "i32"], Flag::LOOP),
    rt("ts_writable_locked", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_lock", "void", &["ptr"], Flag::LOOP),
    rt("ts_writable_unlock", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_abort", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_writable_get_writer", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_wcontroller_error", "void", &["ptr", "ptr"], f(Flag::LOOP, Flag::UNKNOWN)),
    rt("ts_wcontroller_signal", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A write calls the sink, which is code the program wrote, so it unwinds.
    rt("ts_writer_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_write", "ptr", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_writer_close", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_writer_abort", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_writer_release", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_desired", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_ready", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_closed", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The transform, which is one of each back to back. The two accessors hand
    // back the halves it holds; the encoding streams are the same object with
    // a decoder in place of the program's own transformer.
    rt("ts_transform_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_new_from", "ptr", &["ptr", "ptr", "ptr", "double", "ptr", "ptr"], Flag::LOOP),
    rt("ts_transform_readable", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_writable", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_encoding", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_fatal", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_ignore_bom", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Only the label can be wrong, and it is wrong in exactly the way
    // `new TextDecoder` is wrong.
    rt("ts_decoder_stream_new", "ptr", &["ptr", "i32", "i32"], Flag::LOOP),
    rt("ts_encoder_stream_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
];
