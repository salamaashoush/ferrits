//! node's QUIC binding, the one under `lib/node/quic.ts`.
//!
//! An endpoint is a UDP socket and the sessions on it; a session is ngtcp2's
//! connection, carrying nghttp3 where its ALPN is `h3`. A stream is its id.
//! Nothing outside `lib/` can name it.

use super::*;

members! {
    // A UDP socket bound to the address, which `listen` and `connect` both
    // start from.
    "ferrits:internal/quic" {
        fn endpoint(Str, Num) -> QuicEndpoint = Lower::Rt("ts_quic_endpoint_new", &[At(0), At(1)]);
        // A client session from an endpoint to the address: the name it asks
        // for, the ALPN it offers, the roots as PEM and whether the chain
        // must verify.
        fn connect(QuicEndpoint, Str, Num, Str, Str, Str, Bool) -> QuicSession =
            Lower::Rt("ts_quic_endpoint_connect", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
    }

    "QuicEndpoint.prototype" {
        // The certificate and key as PEM, the ALPN names comma-separated, and
        // the function each new session is handed to.
        fn listen(Str, Str, Str, (Fn(QuicSession) -> Void)) -> Num =
            Lower::Rt("ts_quic_endpoint_listen", &[Recv, At(0), At(1), At(2), At(3)]);
        prop address() -> Str = Lower::Rt("ts_quic_endpoint_address", &[Recv]);
        prop port() -> Num = Lower::Rt("ts_quic_endpoint_port", &[Recv]);
        prop busy() -> Bool = Lower::Rt("ts_quic_endpoint_busy", &[Recv]);
        fn close() -> Void = Lower::Rt("ts_quic_endpoint_close", &[Recv]);
        fn ref() -> Void = Lower::Rt("ts_quic_endpoint_ref", &[Recv]);
        fn unref() -> Void = Lower::Rt("ts_quic_endpoint_unref", &[Recv]);
    }

    "QuicSession.prototype" {
        // `(type, id, code, bytes)` for what happens to the session and its
        // streams, `(id, bytes, fin)` for a stream's data, and `(id, kind,
        // names and values in turn, fin)` for an HTTP/3 header block.
        fn setCallbacks((Fn(Num, Num, Num, Buffer) -> Void), (Fn(Num, Buffer, Bool) -> Void),
                        (Fn(Num, Num, [Str], Bool) -> Void)) -> Void =
            Lower::Rt("ts_quic_session_callbacks", &[Recv, At(0), At(1), At(2)]);
        fn start() -> Void = Lower::Rt("ts_quic_session_start", &[Recv]);
        fn openStream(Bool) -> Num = Lower::Rt("ts_quic_session_open_stream", &[Recv, At(0)]);
        fn sendHeaders(Num, [Str], Num, Bool) -> Num =
            Lower::Rt("ts_quic_session_send_headers", &[Recv, At(0), At(1), At(2), At(3)]);
        fn write(Num, Bytes, Num) -> Num = Lower::Rt("ts_quic_session_write", &[Recv, At(0), At(1), At(2)]);
        fn end(Num) -> Num = Lower::Rt("ts_quic_session_end", &[Recv, At(0)]);
        fn resetStream(Num, Num) -> Void = Lower::Rt("ts_quic_session_reset_stream", &[Recv, At(0), At(1)]);
        fn close(Num) -> Void = Lower::Rt("ts_quic_session_close", &[Recv, At(0)]);
        prop closed() -> Bool = Lower::Rt("ts_quic_session_closed", &[Recv]);
        prop isH3() -> Bool = Lower::Rt("ts_quic_session_is_h3", &[Recv]);
        prop alpnProtocol() -> Str = Lower::Rt("ts_quic_session_alpn", &[Recv]);
        prop servername() -> Str = Lower::Rt("ts_quic_session_servername", &[Recv]);
        prop remoteAddress() -> Str = Lower::Rt("ts_quic_session_remote_address", &[Recv]);
        prop remotePort() -> Num = Lower::Rt("ts_quic_session_remote_port", &[Recv]);
    }
}
