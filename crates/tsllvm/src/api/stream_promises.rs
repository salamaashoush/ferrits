//! `node:stream/promises`, which is `pipeline` and `finished` as promises.
//!
//! Not a wrapper over the callback halves. What `stream.pipeline` answers is
//! the destination, so that a program may go on listening to it, and what this
//! one answers is the outcome: a promise that resolves where the source ran
//! out and the sink took everything and rejects with the source's own error
//! where it did not. Two members and one pipe underneath, which is what node
//! has.

use super::*;

members! {
    "stream/promises" {
        fn pipeline((Readable<Buffer>), (Writable<Buffer>)) -> (Promise<Void>) =
            Lower::Rt("ts_stream_pipeline_promise", &[At(0), At(1)]);
        // Which half it is decides the helper, so the parameter is a rule the
        // lowering reads rather than a type one line can spell: a `Readable`
        // and a `Writable` are two types here and node's `finished` takes
        // either.
        //
        // What it answers is node's, terminal state by terminal state: a
        // stream that ran out or was ended resolves, one whose read or write
        // failed rejects with that failure, and one destroyed before either
        // rejects with `Premature close`. Both engines write that message.
        fn finished(_) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::stream::finished);
    }
}
