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
        // Declared and not built. A stream's terminal states are `end`, an
        // error, a failed open and `destroy`, and each of the four would have
        // to settle a promise this holds; node also distinguishes them, a
        // stream destroyed before it ended rejecting with
        // `ERR_STREAM_PREMATURE_CLOSE` rather than resolving. That is a
        // promise per stream and four settle points in `runtime/nodestream.c`,
        // and none of it is written yet.
        fn finished(_) -> (Promise<Void>) = Lower::Todo;
    }
}
