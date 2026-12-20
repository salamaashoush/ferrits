//! node's `Http2Session` binding, the one under `lib/node/internal/http2/`.
//!
//! nghttp2's state for one connection, fed the bytes its socket reads and
//! answering the bytes to write. Nothing outside `lib/` can name it.

use super::*;

members! {
    // `new Http2Session(type)`: a server's when the flag is set, and how many
    // pushed streams a client may hold reserved.
    "ferrits:internal/http2_session" {
        fn create(Bool, Num) -> Http2Session = Lower::Rt("ts_http2_session_new", &[At(0), At(1)]);
        // nghttp2's sentence for one of its error codes.
        fn strerror(Num) -> Str = Lower::Rt("ts_http2_strerror", &[At(0)]);
    }

    "Http2Session.prototype" {
        // The bytes a read gave. A header block is `(id, category, flags,
        // names and values in turn)`, a DATA payload `(id, bytes)`, and the
        // rest `(type, id, code, bytes)`. The answer is how many bytes were
        // taken or nghttp2's negative code.
        fn receive(Bytes, (Fn(Num, Num, Num, [Str]) -> Void), (Fn(Num, Buffer) -> Void),
                   (Fn(Num, Num, Num, Buffer) -> Void)) -> Num =
            Lower::Rt("ts_http2_session_receive", &[Recv, At(0), At(1), At(2), At(3)]);
        // What there is to write, which may be nothing, and the writes taken
        // whole while gathering it.
        fn send((Fn(Num, Num, Num, Buffer) -> Void)) -> Buffer =
            Lower::Rt("ts_http2_session_send", &[Recv, At(0)]);
        prop wantRead() -> Bool = Lower::Rt("ts_http2_session_want_read", &[Recv]);
        prop wantWrite() -> Bool = Lower::Rt("ts_http2_session_want_write", &[Recv]);
        // Header lists are names and values in turn; the second list names
        // the fields never to be indexed, node's `sensitiveHeaders`.
        fn request([Str], [Str], Bool, Bool) -> Num =
            Lower::Rt("ts_http2_session_request", &[Recv, At(0), At(1), At(2), At(3)]);
        fn respond(Num, [Str], [Str], Bool, Bool) -> Num =
            Lower::Rt("ts_http2_session_respond", &[Recv, At(0), At(1), At(2), At(3), At(4)]);
        fn headers(Num, [Str], [Str], Bool) -> Num =
            Lower::Rt("ts_http2_session_headers", &[Recv, At(0), At(1), At(2), At(3)]);
        fn push(Num, [Str], [Str]) -> Num =
            Lower::Rt("ts_http2_session_push", &[Recv, At(0), At(1), At(2)]);
        fn write(Num, Bytes, Num) -> Num =
            Lower::Rt("ts_http2_session_write", &[Recv, At(0), At(1), At(2)]);
        fn end(Num) -> Num = Lower::Rt("ts_http2_session_end", &[Recv, At(0)]);
        fn rstStream(Num, Num) -> Num = Lower::Rt("ts_http2_session_rst", &[Recv, At(0), At(1)]);
        fn goaway(Num, Num, Bytes) -> Num =
            Lower::Rt("ts_http2_session_goaway", &[Recv, At(0), At(1), At(2)]);
        fn ping(Bytes) -> Num = Lower::Rt("ts_http2_session_ping", &[Recv, At(0)]);
        // A server's ALTSVC and ORIGIN frames, which nghttp2 frames and sends.
        fn altsvc(Num, Str, Str) -> Num = Lower::Rt("ts_http2_session_altsvc", &[Recv, At(0), At(1), At(2)]);
        fn origin([Str]) -> Num = Lower::Rt("ts_http2_session_origin", &[Recv, At(0)]);
        // Ids and values in turn.
        fn settings([Num]) -> Num = Lower::Rt("ts_http2_session_settings", &[Recv, At(0)]);
        fn localSetting(Num) -> Num = Lower::Rt("ts_http2_session_local_setting", &[Recv, At(0)]);
        fn remoteSetting(Num) -> Num = Lower::Rt("ts_http2_session_remote_setting", &[Recv, At(0)]);
        // `session.state` and `stream.state`, one number at a time by position.
        fn state(Num) -> Num = Lower::Rt("ts_http2_session_state", &[Recv, At(0)]);
        fn streamState(Num, Num) -> Num =
            Lower::Rt("ts_http2_session_stream_state", &[Recv, At(0), At(1)]);
        fn setLocalWindowSize(Num) -> Num =
            Lower::Rt("ts_http2_session_set_local_window", &[Recv, At(0)]);
        fn destroy() -> Void = Lower::Rt("ts_http2_session_destroy", &[Recv]);
    }
}
