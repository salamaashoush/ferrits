//! `node:stream`'s own `Readable`, which is a web stream and a set of
//! listeners.
//!
//! The four `on_*` helpers are the shape every builtin emitter has: the
//! emitter, the closure, and which of `on`, `once` and `off` the call was.
//! Only `data`'s starts the flow, which is node's rule and the whole
//! difference between this surface and the web one.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_readable_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readable_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Registering a listener may start a read, so each of these can reach the
    // loop; none of them throws.
    rt("ts_readable_on_data", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_readable_on_end", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_readable_on_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_readable_on_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_readable_pause", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readable_resume", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readable_destroy", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // What `for await` steps, which is the stream's own pair.
    rt("ts_readable_step", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readable_step_done", "i32", &["ptr"], Flag::NOUNWIND),
    // The other half. `write` answers whether the caller may keep going,
    // which is node's answer rather than whether the bytes have gone.
    rt("ts_node_writable_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_node_writable_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_on_drain", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_writable_on_finish", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_writable_on_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_writable_on_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_node_writable_write", "i32", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_node_writable_end", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_node_writable_destroy", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_create_write_stream", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `pipe`, which is `pipeTo` on the two web halves.
    rt("ts_readable_pipe", "void", &["ptr", "ptr"], Flag::LOOP),
    // The same, with the outcome reported to a callback as well, which is the
    // whole of what `pipeline` adds over `pipe`.
    rt("ts_stream_pipeline", "void", &["ptr", "ptr", "ptr"], Flag::LOOP),
    // The promise form, which is `node:stream/promises`'s and answers the
    // outcome rather than the destination.
    rt("ts_stream_pipeline_promise", "ptr", &["ptr", "ptr"], Flag::LOOP),
    // `finished`, one per half: the argument's type says which, so nothing is
    // asked at run time to find out.
    rt("ts_readable_finished", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_finished", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A file, read a chunk at a time, behind that shape. The open is
    // synchronous because node's own is, and a missing file is reported
    // through the stream rather than thrown.
    // The second argument is `highWaterMark`, a NaN where none was written;
    // one that is not a whole number is node's `TypeError`.
    rt("ts_create_read_stream", "ptr", &["ptr", "double"], Flag::LOOP),
    // An array already in memory behind the same shape. Nothing is read and
    // nothing waits, so this one reaches neither the loop nor an exception.
    rt("ts_readable_from", "ptr", &["ptr"], Flag::NOUNWIND),
    // The same over a generator and over an async generator. Neither is run
    // here: node asks an iterator for its first value from inside the first
    // read, so making the stream starts nothing.
    rt("ts_readable_from_gen", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_readable_from_agen", "ptr", &["ptr"], Flag::NOUNWIND),
    // A `for await` left before the stream ran out. It runs a generator's
    // `finally` blocks, and whatever one of those throws becomes the stream's
    // error rather than an exception here.
    rt("ts_readable_abandon", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A duplex, which is one of each half held as one object: a zlib stream
    // is the first. Each helper is its half's own under the pair's name.
    rt("ts_duplex_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_duplex_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_duplex_on_data", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_duplex_on_end", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_duplex_on_error", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_duplex_on_close", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_duplex_on_finish", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_duplex_on_drain", "void", &["ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_duplex_pause", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_duplex_resume", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_duplex_write", "i32", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_duplex_end", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_duplex_destroy", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_duplex_destroyed", "i32", &["ptr"], Flag::NOUNWIND),
    // Either half, counted, for a `pipe` that takes one.
    rt("ts_duplex_readable", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_duplex_writable", "ptr", &["ptr"], Flag::NOUNWIND),
    // What `for await` steps and what it owes the stream on the way out.
    rt("ts_duplex_step", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_duplex_abandon", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The stream that was underneath either half all along, handed over with a
    // reference of its own.
    rt("ts_readable_to_web", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_node_writable_to_web", "ptr", &["ptr"], Flag::NOUNWIND),
    // The same two over the descriptor a `FileHandle` holds. Each takes it,
    // and each throws where the handle has already given it up, which is
    // node's own answer for both.
    rt("ts_fh_create_read_stream", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_fh_create_write_stream", "ptr", &["ptr"], Flag::LOOP),
];
