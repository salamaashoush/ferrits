//! `node:stream`, and the web streams that are the real ones.
//!
//! Web streams have the simpler contract and are what `fetch` needs anyway, so
//! they are the primitive and node's shape is the adapter over them. WinterTC
//! requires them, and four surfaces are defined in terms of a `ReadableStream`
//! rather than merely returning one: `Request.body` and `Response.body`, the
//! encoding streams, `fetch`, and TC55's `Socket`, which is a `readable` and a
//! `writable` and nothing else.
//!
//! What makes it a stream rather than a queue with a promise on it is that the
//! consumer's appetite reaches the source: `runtime/stream.c` maps it onto
//! `http_arm`, so a handler that stops reading stops the reads and a client
//! that keeps sending fills a socket buffer rather than this process. `pipeTo`
//! is where both halves of that meet, and the rule is one sentence: the next
//! chunk is read only once the sink has taken the last one.
//!
//! `for await (const chunk of stream)` is the whole of what is built for
//! consuming one. It reuses the lowering written for an async generator
//! unchanged, because from the loop's side the two are the same pair: a
//! promise per step and a question about whether it was the last.
//!
//! A callback a program writes here answers nothing or a promise of nothing,
//! and the runtime has to be told which. `void` and `Promise<void>` do not
//! agree about whether anything comes back, so calling one as the other reads
//! a return register nobody wrote; `Awaitable` gets away with that for
//! `serve`'s handler because both its arms answer a pointer, and cannot here.
//! What can is the literal being written at the call: the builder reads each
//! function's own type and hands the runtime a bit for it. A source's `start`
//! and `pull` are waited on that way. Its `cancel`, a sink's callbacks and a
//! transformer's still answer nothing, because nothing waits for their promise
//! yet, and each refuses an `async` form by name.
//!
//! A stream that fails keeps what it failed with: `error` takes any value and
//! every read from then on rejects with that value, not with a sentence about
//! it.

use super::*;

members! {
    "stream" {
        // `pipeline(source, destination, callback)`, which is `pipe` with the
        // outcome reported: the callback is handed nothing where it ran to
        // the end and the source's own error where it did not, and the answer
        // is the destination, so a program may go on listening to it.
        //
        // Two streams and a callback, which is the shape a file copy is.
        // Node also takes any number of transforms between them and has a
        // promise-shaped half in `stream/promises`; a call with a different
        // count is an arity error naming it rather than a silent half of one.
        fn pipeline((Readable<Buffer>), (Writable<Buffer>), (Fn((Opt<Error>)) -> Void))
            -> (Writable<Buffer>) =
            Lower::Custom(crate::build::lower::stream::pipeline);
    }

    "ReadableStream.prototype" {
        // Whether a reader holds it. `for await` takes the lock for the length
        // of the loop and gives it back on the way out, which is what stops
        // two consumers reading alternate chunks.
        prop locked() -> Bool = Lower::Rt("ts_stream_locked", &[Recv]);
        // The consumer will not read the rest. Whatever is queued is dropped
        // and the source is told, which for a request body is what stops the
        // connection reading one nobody wants.
        fn cancel() -> (Promise<Void>) = Lower::Rt("ts_stream_cancel", &[Recv]);

        // A reader, and taking one locks the stream. A second is a
        // `TypeError` rather than a value, which is the whole reason the lock
        // is observable.
        fn getReader() -> (Reader<Elem>) =
            Lower::Rt("ts_stream_get_reader", &[Recv]);

        // Two branches over one source. The runtime answers an array of two
        // and the builder reads the pair out of it, because a tuple is a
        // layout the compiler lays out and the runtime knows nothing about.
        fn tee() -> (Tuple<(Stream<Elem>), (Stream<Elem>)>) = Lower::Custom(crate::build::lower::stream::tee);

        // Everything this reads into a sink, settling when the source runs out
        // and the sink has been closed. Both ends are locked for the length of
        // it and unlocked on the way out.
        fn pipeTo((Sink<Elem>)) -> (Promise<Void>) =
            Lower::Rt("ts_stream_pipe_to", &[Recv, At(0)]);

        // The readable half of a transform this is piped into. What it answers
        // depends on its argument rather than on its receiver, which is the one
        // signature here the table cannot spell, so `infer.rs` has the arm.
        fn pipeThrough((Transform<Elem, Elem>)) -> (Stream<Elem>) = Lower::Custom(crate::build::lower::stream::pipe_through);

        // The async iterator `for await` already is. Spelling it out would
        // answer an object with `next` on it, which is the lowering rather than
        // the loop, and nothing here needs one yet. `ReadableStream.from` is a
        // static rather than a member and is named where the statics are.
        fn values() -> Void = Lower::Todo;
    }

    // What `read()` answers is `{ value, done }`, which is a layout rather than
    // a type the table can spell, so it is the one member here that `infer.rs`
    // synthesises: the same arm an async generator's `next()` already has, for
    // the same reason and against the same lowering.
    "ReadableStreamDefaultReader.prototype" {
        fn releaseLock() -> Void = Lower::Rt("ts_reader_release", &[Recv]);
        fn cancel() -> (Promise<Void>) = Lower::Rt("ts_reader_cancel", &[Recv]);

        // Settles when the stream closes and rejects when it errors. The
        // promise is built on the first ask, so a stream nobody asks about
        // costs nothing for it.
        prop closed() -> (Promise<Void>) = Lower::Rt("ts_reader_closed", &[Recv]);
    }

    // What a program's own stream is filled through. It is the stream under a
    // second type, so there is one object and one counting pair; the split is
    // the type checker's and it is what stops a source reading what it is
    // supposed to be writing.
    "ReadableStreamDefaultController.prototype" {
        fn enqueue(Elem) -> Void = Lower::Rt("ts_controller_enqueue", &[Recv, At(0)]);
        fn close() -> Void = Lower::Rt("ts_controller_close", &[Recv]);
        // Any value, because the stream fails with the value itself: every
        // read from then on rejects with it, an `Error` still the object it
        // was and a string still a string. No argument is `undefined`, which
        // is a reason like any other.
        opt0 error(Unknown) -> Void =
            Lower::Rt("ts_controller_error", &[Recv, AtOr(0, Lit::Undef)]);
        // How much the consumer has room for, which is what a source that can
        // produce any amount asks before it does.
        prop desiredSize() -> Num = Lower::Rt("ts_controller_desired", &[Recv]);
    }

    "WritableStream.prototype" {
        prop locked() -> Bool = Lower::Rt("ts_writable_locked", &[Recv]);
        // A writer, and taking one locks the stream, exactly as a reader locks
        // a readable. A second is a `TypeError`.
        fn getWriter() -> (Writer<Elem>) =
            Lower::Rt("ts_writable_get_writer", &[Recv]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_writable_close", &[Recv]);
        fn abort() -> (Promise<Void>) = Lower::Rt("ts_writable_abort", &[Recv]);
    }

    "WritableStreamDefaultWriter.prototype" {
        fn write(Elem) -> (Promise<Void>) =
            Lower::Rt("ts_writer_write", &[Recv, At(0)]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_writer_close", &[Recv]);
        fn abort() -> (Promise<Void>) = Lower::Rt("ts_writer_abort", &[Recv]);
        fn releaseLock() -> Void = Lower::Rt("ts_writer_release", &[Recv]);
        // How much the sink has room for. A synchronous sink never queues, so
        // this is the whole of the mark while the stream is open.
        prop desiredSize() -> Num = Lower::Rt("ts_writer_desired", &[Recv]);
        // Settles when the sink has room, which for a synchronous sink is now.
        prop ready() -> (Promise<Void>) = Lower::Rt("ts_writer_ready", &[Recv]);
        prop closed() -> (Promise<Void>) = Lower::Rt("ts_writer_closed", &[Recv]);
    }

    // The writable under a second type, which is what a sink is handed. The
    // split is what stops a `write` writing into the stream it is the sink of.
    "WritableStreamDefaultController.prototype" {
        opt0 error(Unknown) -> Void =
            Lower::Rt("ts_wcontroller_error", &[Recv, AtOr(0, Lit::Undef)]);
        // An `AbortSignal` that fires when the stream is aborted. Raising one
        // from the runtime is what it needs and nothing does that yet.
        prop signal() -> Void = Lower::Todo;
    }

    "TransformStream.prototype" {
        prop readable() -> (Stream<Out>) =
            Lower::Rt("ts_transform_readable", &[Recv]);
        prop writable() -> (Sink<In>) = Lower::Rt("ts_transform_writable", &[Recv]);
    }

    // The readable half under a second type, so `enqueue`, `error` and
    // `desiredSize` are the readable controller's and `terminate` is its
    // `close`. There is no object here of its own.
    "TransformStreamDefaultController.prototype" {
        fn enqueue(Elem) -> Void = Lower::Rt("ts_controller_enqueue", &[Recv, At(0)]);
        opt0 error(Unknown) -> Void =
            Lower::Rt("ts_controller_error", &[Recv, AtOr(0, Lit::Undef)]);
        fn terminate() -> Void = Lower::Rt("ts_controller_close", &[Recv]);
        prop desiredSize() -> Num = Lower::Rt("ts_controller_desired", &[Recv]);
    }
}
