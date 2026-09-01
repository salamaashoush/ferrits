//! `node:tls`, over the sockets that already exist.
//!
//! A TLS socket is the same `TsWatch` a plain one is, with a record layer over
//! its byte stream: `runtime/net.c` owns the descriptor, the poller
//! registration and the one-operation-per-direction rule, and `runtime/tls.c`
//! adds three functions the watcher calls instead of `recv` and `send`. That
//! is why a program that opens a plain socket links none of BoringSSL's SSL
//! layer, and why every member below that is not about certificates is the
//! same helper `net/promises` names.
//!
//! The shape is `net/promises`', for the reason that file gives: node's own
//! `tls` is an `EventEmitter`, and the promise-returning half is the one that
//! monomorphises. Node's names are declared beside them and not built, so a
//! program reaching for `createServer` is told which member is missing.
//!
//! **Trust anchors are the system's.** Node bundles Mozilla's list, which is
//! 69,632 bytes in every binary and a list that goes stale between releases;
//! this reads the store the platform keeps up to date, as every other native
//! toolchain does. It is a divergence, it is named in `ROADMAP.md`, and a
//! program that wants an exact set passes `ca`.

use super::*;

members! {
    "tls" {
        // The certificate, the key and the roots, read at the call: what the
        // runtime needs is four strings and a flag, and an option this does
        // not implement is an error naming it rather than one ignored.
        opt0 createSecureContext(Opts) -> _ from context_ty =
            Lower::Custom(crate::build::lower::tls::secure_context);

        // `connect(port, host, options)`. Node's own answers a socket and
        // fires `secureConnect` later; this answers the handshake, because a
        // connection that has not negotiated has nothing a program can do
        // with it.
        opt1 connect(Num, Str, Opts) -> _ from connect_ty =
            Lower::Custom(crate::build::lower::tls::connect);

        // The server half, which is a plain listener: the certificate belongs
        // to `accept`, because a server that answers more than one name has a
        // context per name and one listener over all of them.
        opt1 listen(Num, Str) -> (Promise<TlsServer>) =
            Lower::Custom(crate::build::lower::tls::listen);

        // What this build trusts, which is the platform's store rather than
        // node's bundled list: the same divergence `ROADMAP.md` names for
        // verification itself. Each entry is the PEM text as it is stored, so
        // a program can hand one straight back as `ca`.
        prop rootCertificates() -> [Str] =
            Lower::Rt("ts_tls_root_certificates", &[]);

        // Declared and not built. Node's server is an `EventEmitter` whose
        // `secureConnection` event carries the socket, which is the shape the
        // module docstring says this does not take; the other two take a
        // certificate object, and the whole certificate is not a value here.
        opt0 createServer(Opts, Str) -> _ = Lower::Todo;
        fn checkServerIdentity(Str, Str) -> Str = Lower::Todo;
        fn createSecurePair(Str) -> Str = Lower::Todo;
    }

    "tls.Server.prototype" {
        prop port() -> Num = Lower::Rt("ts_watch_port", &[Recv]);
        prop address() -> Str = Lower::Rt("ts_watch_address", &[Recv]);
        prop fd() -> Num = Lower::Rt("ts_watch_fd", &[Recv]);
        // The TCP accept and the handshake over it as one operation. A socket
        // whose negotiation failed never reaches the program: the promise
        // rejects instead, which is what stops a server writing a reply into
        // a connection that has no session.
        fn accept(SecureContext) -> (Promise<TlsSocket>) =
            Lower::Rt("ts_tls_accept", &[Recv, At(0)]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_socket_close", &[Recv]);
    }

    "TLSSocket.prototype" {
        // The socket half, which is the plain socket's own: the record layer
        // is underneath these rather than beside them.
        fn read(Bytes) -> (Promise<Num>) = Lower::Rt("ts_socket_read", &[Recv, At(0)]);
        fn write(Bytes) -> (Promise<Num>) = Lower::Rt("ts_socket_write", &[Recv, At(0)]);
        fn close() -> (Promise<Void>) = Lower::Rt("ts_socket_close", &[Recv]);
        prop remoteAddress() -> Str = Lower::Rt("ts_watch_peer_address", &[Recv]);
        prop remotePort() -> Num = Lower::Rt("ts_watch_peer_port", &[Recv]);
        prop localAddress() -> Str = Lower::Rt("ts_watch_address", &[Recv]);
        prop localPort() -> Num = Lower::Rt("ts_watch_port", &[Recv]);
        prop fd() -> Num = Lower::Rt("ts_watch_fd", &[Recv]);

        // What the handshake settled. `authorized` is the verification result
        // and `authorizationError` the reason where it failed, which is node's
        // pair of names for one answer.
        prop alpnProtocol() -> Str = Lower::Rt("ts_tls_alpn", &[Recv]);
        prop authorized() -> Bool = Lower::Rt("ts_tls_authorized", &[Recv]);
        prop authorizationError() -> Str = Lower::Rt("ts_tls_auth_error", &[Recv]);
        // Node spells the version `getProtocol()` and the cipher
        // `getCipher().name`; both are settled once by the handshake and
        // neither changes, so they are properties here.
        prop protocol() -> Str = Lower::Rt("ts_tls_protocol", &[Recv]);
        prop cipher() -> Str = Lower::Rt("ts_tls_cipher", &[Recv]);
        // The two lines of the peer's certificate a program actually reads.
        // `getPeerCertificate` answers an object of eighteen fields, several
        // of which are certificates themselves; these are the two that are a
        // string in every implementation.
        prop peerSubject() -> Str = Lower::Rt("ts_tls_peer_subject", &[Recv]);
        prop peerIssuer() -> Str = Lower::Rt("ts_tls_peer_issuer", &[Recv]);

        // The session, as the bytes a resumption would need. Empty before the
        // handshake and empty where the peer issued no ticket.
        fn getSession() -> Buffer = Lower::Rt("ts_tls_get_session", &[Recv]);

        // Declared and not built. `getPeerCertificate` answers an object of
        // eighteen fields, several of which are certificates themselves, and
        // no one record can be that; the two lines of it a program reads are
        // properties above. Renegotiation does not exist in TLS 1.3 and this
        // build's floor is 1.2, so the name would only ever refuse.
        fn getPeerCertificate(Bool) -> _ = Lower::Todo;
        fn renegotiate(Opts, Str) -> Bool = Lower::Todo;
    }

    "SecureContext.prototype" {
        // Nothing to ask a context: it is what a connection is made from and
        // holds no state a program can see. Declared so the surface names it.
        prop options() -> _ = Lower::Todo;
    }
}

/// The options every one of these takes, checked by a rule because the
/// declared parameter cannot say what they are.
///
/// `Opts` alone is not enough on its own: a member declaring one and having no
/// rule has its argument checked against `unknown`, which widens the object
/// and everything in it. That is what made `ALPNProtocols: ["h2"]` an array of
/// `unknown` cells where the lowering read `TsString *` slots, so the join
/// walked tagged words as pointers.
fn check_options(r: &dyn Ret, at: usize, member: &str) -> Result<(), String> {
    let Some(arg) = r.args().get(at) else { return Ok(()) };
    let Ty::Shape(i) = arg.inner() else {
        return Err(format!(
            "`{member}` takes its options as an object written out at the call, \
             and this is a `{arg}`"
        ));
    };
    for f in r.fields_of(*i) {
        let want = match f.name.as_str() {
            "cert" | "key" | "ca" | "servername" => Ty::Str,
            "rejectUnauthorized" => Ty::Bool,
            // Node's own is an array of names and the wire wants one
            // length-prefixed list, so both spellings are read: the array is
            // joined where it is written.
            "ALPNProtocols" => {
                if !matches!(f.ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
                    && !matches!(f.ty.inner(), Ty::Array(e) if matches!(e.inner(), Ty::Str))
                {
                    return Err(format!(
                        "`ALPNProtocols` is a list of names, as `[\"h2\"]` or \
                         `\"h2,http/1.1\"`, and this is a `{}`",
                        f.ty
                    ));
                }
                continue;
            }
            other => {
                return Err(format!(
                    "`{member}` here reads `cert`, `key`, `ca`, `ALPNProtocols`, \
                     `rejectUnauthorized` and `servername`, and this object has a \
                     `{other}`"
                ))
            }
        };
        if f.ty.inner() != &want {
            return Err(format!(
                "`{member}`'s `{}` has to be a `{want}`, and this is a `{}`",
                f.name, f.ty
            ));
        }
    }
    Ok(())
}

fn context_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    check_options(r, 0, "createSecureContext")?;
    Ok(Ty::SecureContext)
}

fn connect_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::Num) => {}
        Some(other) => return Err(format!("`connect` takes a port, and this is a `{other}`")),
        None => return Err("`connect` needs a port".into()),
    }
    if let Some(host) = r.args().get(1) {
        if !matches!(host.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            return Err(format!("`connect`'s host is a string, and this is a `{host}`"));
        }
    }
    check_options(r, 2, "connect")?;
    Ok(Ty::Promise(Box::new(Ty::TlsSocket)))
}
