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
//! that keeps sending fills a socket buffer rather than this process.
//!
//! `for await (const chunk of stream)` is the whole of what is built for
//! consuming one. It reuses the lowering written for an async generator
//! unchanged, because from the loop's side the two are the same pair: a
//! promise per step and a question about whether it was the last.

use super::*;

members! {
    "stream" {
        fn pipeline(Str, Str) -> Str = Lower::Todo;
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

        fn tee() -> Void = Lower::Todo;
        fn pipeTo() -> Void = Lower::Todo;
        fn pipeThrough() -> Void = Lower::Todo;
        fn values() -> Void = Lower::Todo;
    }

    // What `read()` answers is `{ value, done }`, which is a layout rather than
    // a type the table can spell, so it is the one member here that `infer.rs`
    // synthesises: the same arm an async generator's `next()` already has, for
    // the same reason and against the same lowering.
    "ReadableStreamDefaultReader.prototype" {
        fn releaseLock() -> Void = Lower::Rt("ts_reader_release", &[Recv]);
        fn cancel() -> (Promise<Void>) = Lower::Rt("ts_reader_cancel", &[Recv]);

        // Settles when the stream closes or errors, which needs somewhere to
        // hang a promise that nothing has asked for yet.
        prop closed() -> (Promise<Void>) = Lower::Todo;
    }

    // What a program's own stream is filled through. It is the stream under a
    // second type, so there is one object and one counting pair; the split is
    // the type checker's and it is what stops a source reading what it is
    // supposed to be writing.
    "ReadableStreamDefaultController.prototype" {
        fn enqueue(Bytes) -> Void = Lower::Rt("ts_controller_enqueue", &[Recv, At(0)]);
        fn close() -> Void = Lower::Rt("ts_controller_close", &[Recv]);
        fn error(Str) -> Void = Lower::Rt("ts_controller_error", &[Recv, At(0)]);
        // How much the consumer has room for, which is what a source that can
        // produce any amount asks before it does.
        prop desiredSize() -> Num = Lower::Rt("ts_controller_desired", &[Recv]);
    }

    "WritableStream.prototype" {
        fn getWriter() -> Str = Lower::Todo;
        fn close() -> Str = Lower::Todo;
    }
}
