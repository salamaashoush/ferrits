//! node's `stream_wrap`, the handle under a `Socket`.
//!
//! A descriptor read and written by callbacks registered once, which
//! `lib/node/internal/stream_wrap.ts` builds its `Duplex` over the way node's
//! `net.Socket` is built over a `Pipe`. Nothing outside `lib/` can name it.

use super::*;

members! {
    // node's `pipe_wrap`: `new Pipe()` opened over a descriptor it takes
    // ownership of, which is what `net.Socket({ fd })` builds on.
    "tsllvm:internal/pipe_wrap" {
        fn open(Num) -> StreamWrap = Lower::Rt("ts_stream_wrap_open", &[At(0)]);
    }

    "StreamHandle.prototype" {
        // `onread(nread, buffer)`: the bytes as they arrive, then libuv's
        // end of file or a negative errno with an empty buffer.
        fn onRead((Fn(Num, Buffer) -> Void)) -> Void =
            Lower::Rt("ts_stream_wrap_on_read", &[Recv, At(0)]);
        // What a write that had to wait hears when it has gone: zero or a
        // negative errno.
        fn onWrite((Fn(Num) -> Void)) -> Void =
            Lower::Rt("ts_stream_wrap_on_write", &[Recv, At(0)]);
        fn readStart() -> Num = Lower::Rt("ts_stream_wrap_read_start", &[Recv]);
        fn readStop() -> Num = Lower::Rt("ts_stream_wrap_read_stop", &[Recv]);
        // Each answers 0 where the kernel took all of it, 1 where the rest
        // waits for `onWrite`, or a negative errno.
        fn writeBuffer(Bytes) -> Num = Lower::Rt("ts_stream_wrap_write", &[Recv, At(0)]);
        fn writeUtf8String(Str) -> Num = Lower::Rt("ts_stream_wrap_write_utf8", &[Recv, At(0)]);
        fn writev([Bytes]) -> Num = Lower::Rt("ts_stream_wrap_writev", &[Recv, At(0)]);
        // Ends the write side once what waits has gone, answering on a later
        // turn.
        fn shutdown((Fn(Num) -> Void)) -> Num = Lower::Rt("ts_stream_wrap_shutdown", &[Recv, At(0)]);
        fn close() -> Void = Lower::Rt("ts_stream_wrap_close", &[Recv]);
        prop fd() -> Num = Lower::Rt("ts_stream_wrap_fd", &[Recv]);
        prop bytesRead() -> Num = Lower::Rt("ts_stream_wrap_bytes_read", &[Recv]);
        prop bytesWritten() -> Num = Lower::Rt("ts_stream_wrap_bytes_written", &[Recv]);
        prop writeQueueSize() -> Num = Lower::Rt("ts_stream_wrap_queue_size", &[Recv]);
    }
}
