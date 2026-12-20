//! node's `stream_wrap`, the handle under a `Socket`.
//!
//! A descriptor read and written by callbacks registered once, which
//! `lib/node/internal/stream_wrap.ts` builds its `Duplex` over the way node's
//! `net.Socket` is built over a `Pipe`. Nothing outside `lib/` can name it.

use super::*;

members! {
    // node's `pipe_wrap`: `new Pipe()` opened over a descriptor it takes
    // ownership of, which is what `net.Socket({ fd })` builds on.
    "ferrits:internal/pipe_wrap" {
        fn open(Num) -> StreamWrap = Lower::Rt("ts_stream_wrap_open", &[At(0)]);
        // `new Pipe(PipeConstants.SOCKET | SERVER)`: a Unix domain socket
        // with no descriptor until `bindPath` or `connectPath`.
        fn create() -> StreamWrap = Lower::Rt("ts_pipe_wrap_new", &[]);
    }

    // node's `tcp_wrap`: `new TCP(...)`, a socket whose descriptor `bind` or
    // `connect` makes for the family the address is.
    "ferrits:internal/tcp_wrap" {
        fn create() -> StreamWrap = Lower::Rt("ts_tcp_wrap_new", &[]);
    }

    "StreamHandle.prototype" {
        // `new TLSSocket(socket)`: the record layer under this handle's own
        // descriptor, as a server or a client naming the server it wants, and
        // whether a server asks for the client's chain and requires one.
        // Every read and write goes through it from here, and `onhandshake`
        // hears 0 or a negative errno, `tlsError` saying why. A client offers
        // the session it is given, empty for none; a server with `sni` set
        // pauses for `oncert`, which answers with `certDone`, and a client
        // hears `onsession` when the server hands it a session to keep.
        fn startTls(SecureContext, Bool, Str, Bool, Bool, Bytes, Bool, (Fn(Num) -> Void), (Fn() -> Void), (Fn() -> Void)) -> Num =
            Lower::Rt("ts_stream_wrap_start_tls", &[Recv, At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8), At(9)]);
        fn certDone(SecureContext) -> Void = Lower::Rt("ts_stream_wrap_cert_done", &[Recv, At(0)]);
        prop tlsError() -> Str = Lower::Rt("ts_stream_wrap_tls_error", &[Recv]);
        // What the handshake settled, read off the record layer the way the
        // other sockets' are. `verifyCode` is node's name for why the chain
        // did not verify, empty where it did.
        prop alpnProtocol() -> Str = Lower::Rt("ts_tls_alpn", &[Recv]);
        prop verifyCode() -> Str = Lower::Rt("ts_tls_verify_code", &[Recv]);
        prop verifyMessage() -> Str = Lower::Rt("ts_tls_verify_message", &[Recv]);
        prop hasPeerCertificate() -> Bool = Lower::Rt("ts_tls_has_peer_cert", &[Recv]);
        prop servername() -> Str = Lower::Rt("ts_tls_servername", &[Recv]);
        prop sessionReused() -> Bool = Lower::Rt("ts_tls_session_reused", &[Recv]);
        prop tlsProtocol() -> Str = Lower::Rt("ts_tls_protocol", &[Recv]);
        prop tlsCipher() -> Str = Lower::Rt("ts_tls_cipher", &[Recv]);
        prop tlsCipherStandard() -> Str = Lower::Rt("ts_tls_cipher_standard", &[Recv]);
        fn getSession() -> Buffer = Lower::Rt("ts_tls_get_session", &[Recv]);
        fn getFinished() -> Buffer = Lower::Rt("ts_tls_get_finished", &[Recv]);
        fn getPeerFinished() -> Buffer = Lower::Rt("ts_tls_get_peer_finished", &[Recv]);
        fn exportKeyingMaterial(Num, Str, Bytes, Bool) -> Buffer =
            Lower::Rt("ts_tls_export_keying_material", &[Recv, At(0), At(1), At(2), At(3)]);
        fn getTicket() -> Buffer = Lower::Rt("ts_tls_get_ticket", &[Recv]);
        prop localCertRaw() -> Buffer = Lower::Rt("ts_tls_local_cert_raw", &[Recv]);
        // The peer's certificate a field at a time, which `TLSSocket`'s
        // `getPeerCertificate` puts together.
        prop certSubject() -> (Record<Unknown>) = Lower::Rt("ts_tls_cert_subject", &[Recv]);
        prop certIssuer() -> (Record<Unknown>) = Lower::Rt("ts_tls_cert_issuer", &[Recv]);
        prop certAltname() -> Str = Lower::Rt("ts_tls_cert_altname", &[Recv]);
        prop certInfoAccess() -> (Record<[Str]>) = Lower::Rt("ts_tls_cert_info_access", &[Recv]);
        prop certCa() -> Bool = Lower::Rt("ts_tls_cert_ca", &[Recv]);
        prop certModulus() -> (Opt<Str>) = Lower::Rt("ts_tls_cert_modulus", &[Recv]);
        prop certExponent() -> (Opt<Str>) = Lower::Rt("ts_tls_cert_exponent", &[Recv]);
        prop certAsn1Curve() -> (Opt<Str>) = Lower::Rt("ts_tls_cert_asn1_curve", &[Recv]);
        prop certNistCurve() -> (Opt<Str>) = Lower::Rt("ts_tls_cert_nist_curve", &[Recv]);
        prop certBits() -> Num = Lower::Rt("ts_tls_cert_bits", &[Recv]);
        prop certPubkey() -> Buffer = Lower::Rt("ts_tls_cert_pubkey", &[Recv]);
        prop certRaw() -> Buffer = Lower::Rt("ts_tls_cert_raw", &[Recv]);
        prop certValidFrom() -> Str = Lower::Rt("ts_tls_cert_valid_from", &[Recv]);
        prop certValidTo() -> Str = Lower::Rt("ts_tls_cert_valid_to", &[Recv]);
        fn certFingerprint(Num) -> Str = Lower::Rt("ts_tls_cert_fingerprint", &[Recv, At(0)]);
        prop certSerial() -> Str = Lower::Rt("ts_tls_cert_serial", &[Recv]);
        prop certExtKeyUsage() -> [Str] = Lower::Rt("ts_tls_cert_ext_key_usage", &[Recv]);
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
        fn writeLatin1String(Str) -> Num = Lower::Rt("ts_stream_wrap_write_latin1", &[Recv, At(0)]);
        fn writeHttp(Str, Str, Bool, Bool) -> Num =
            Lower::Rt("ts_stream_wrap_write_http", &[Recv, At(0), At(1), At(2), At(3)]);
        fn writev([Bytes]) -> Num = Lower::Rt("ts_stream_wrap_writev", &[Recv, At(0)]);
        // Ends the write side once what waits has gone, answering on a later
        // turn.
        fn shutdown((Fn(Num) -> Void)) -> Num = Lower::Rt("ts_stream_wrap_shutdown", &[Recv, At(0)]);
        // `close(callback)`: the descriptor goes now and the callback runs
        // in the close phase of this turn, which is where node's does.
        fn close((Fn() -> Void)) -> Void = Lower::Rt("ts_stream_wrap_close", &[Recv, At(0)]);
        // `bind(address, port, flags)` and `bind6`, one call whose family
        // is the address's. The flags are `UV_TCP_IPV6ONLY` and
        // `UV_TCP_REUSEPORT`.
        fn bind(Str, Num, Num) -> Num = Lower::Rt("ts_tcp_wrap_bind", &[Recv, At(0), At(1), At(2)]);
        fn bindPath(Str) -> Num = Lower::Rt("ts_pipe_wrap_bind", &[Recv, At(0)]);
        fn fchmod(Num) -> Num = Lower::Rt("ts_pipe_wrap_fchmod", &[Recv, At(0)]);
        // `onconnection(status, client)`, every connection the kernel has
        // waiting as a handle of its own. A failed accept is a negative
        // status, with this handle in the second place.
        fn listen(Num, (Fn(Num, StreamWrap) -> Void)) -> Num =
            Lower::Rt("ts_stream_wrap_listen", &[Recv, At(0), At(1)]);
        // `connect(req, address, port)`, whose `oncomplete` hears the status
        // on a later turn however soon the kernel finished.
        fn connect(Str, Num, (Fn(Num) -> Void)) -> Num =
            Lower::Rt("ts_tcp_wrap_connect", &[Recv, At(0), At(1), At(2)]);
        fn connectPath(Str, (Fn(Num) -> Void)) -> Num =
            Lower::Rt("ts_pipe_wrap_connect", &[Recv, At(0), At(1)]);
        // `getsockname(out)` and `getpeername(out)` answer the status and
        // leave the three fields on the handle for the readings below; the
        // family is 4 or 6.
        fn getsockname() -> Num = Lower::Rt("ts_tcp_wrap_getsockname", &[Recv]);
        fn getpeername() -> Num = Lower::Rt("ts_tcp_wrap_getpeername", &[Recv]);
        prop sockAddress() -> Str = Lower::Rt("ts_tcp_wrap_sock_address", &[Recv]);
        prop sockPort() -> Num = Lower::Rt("ts_tcp_wrap_sock_port", &[Recv]);
        prop sockFamily() -> Num = Lower::Rt("ts_tcp_wrap_sock_family", &[Recv]);
        prop peerAddress() -> Str = Lower::Rt("ts_tcp_wrap_peer_address", &[Recv]);
        prop peerPort() -> Num = Lower::Rt("ts_tcp_wrap_peer_port", &[Recv]);
        prop peerFamily() -> Num = Lower::Rt("ts_tcp_wrap_peer_family", &[Recv]);
        fn setNoDelay(Bool) -> Num = Lower::Rt("ts_tcp_wrap_set_no_delay", &[Recv, At(0)]);
        // The delay in seconds, as node's `setKeepAlive` hands it on.
        fn setKeepAlive(Bool, Num) -> Num = Lower::Rt("ts_tcp_wrap_set_keep_alive", &[Recv, At(0), At(1)]);
        // The TOS byte or IPv6 traffic class; the getter answers it or a
        // negative errno.
        fn setTypeOfService(Num) -> Num = Lower::Rt("ts_tcp_wrap_set_tos", &[Recv, At(0)]);
        fn getTypeOfService() -> Num = Lower::Rt("ts_tcp_wrap_get_tos", &[Recv]);
        fn ref() -> Void = Lower::Rt("ts_stream_wrap_ref", &[Recv]);
        fn unref() -> Void = Lower::Rt("ts_stream_wrap_unref", &[Recv]);
        fn hasRef() -> Bool = Lower::Rt("ts_stream_wrap_has_ref", &[Recv]);
        // Closes with an RST, node's `resetAndDestroy`, the callback as
        // `close`'s.
        fn reset((Fn() -> Void)) -> Num = Lower::Rt("ts_tcp_wrap_reset", &[Recv, At(0)]);
        prop fd() -> Num = Lower::Rt("ts_stream_wrap_fd", &[Recv]);
        prop bytesRead() -> Num = Lower::Rt("ts_stream_wrap_bytes_read", &[Recv]);
        prop bytesWritten() -> Num = Lower::Rt("ts_stream_wrap_bytes_written", &[Recv]);
        prop writeQueueSize() -> Num = Lower::Rt("ts_stream_wrap_queue_size", &[Recv]);
    }
}
