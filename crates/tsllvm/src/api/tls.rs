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

use std::sync::Arc;
use super::*;

members! {
    // What `lib/node/tls.ts` makes its contexts with: the certificate, the
    // key, the roots and the ALPN list as PEM and comma-separated text, an
    // empty string where the option is absent.
    "tsllvm:internal/tls_wrap" {
        fn createContext(Str, Str, Str, Str, Bool, Bool) -> SecureContext =
            Lower::Rt("ts_tlsctx_new", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        prop rootCertificates() -> [Str] = Lower::Rt("ts_tls_root_certificates", &[]);
    }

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

        // Node's server is an `EventEmitter` whose `secureConnection` event
        // carries the socket, which is the shape the module docstring says
        // this does not take. `listen` and `accept` above are the same server
        // with the promise shape, and `https.createServer` is the event-shaped
        // one for the protocol anybody writing this actually wants.
        opt0 createServer(Opts, Str) -> _ = Lower::Refused(
            "node's `tls.createServer` answers an `EventEmitter` whose \
             `secureConnection` event carries the socket; `tls.listen` and \
             `server.accept(context)` are that server with the promise shape \
             this module takes, and `https.createServer` is the event-shaped \
             one over HTTP");
        // The hostname check the handshake already did, as a function a
        // program can run again over a certificate it has in hand.
        fn checkServerIdentity(Str, Opts) -> _ from identity_ty =
            Lower::Custom(crate::build::lower::tls::check_server_identity);
        // Deprecated in node itself since 0.11, and what it wrapped was
        // OpenSSL's BIO pair: a TLS session over a pair of memory buffers
        // rather than a socket. Nothing here has the shape to hand one back.
        fn createSecurePair(Str) -> Str = Lower::Refused(
            "node deprecated this in 0.11 and documents `tls.TLSSocket` in its \
             place. It wrapped a BIO pair, which is a session over two memory \
             buffers rather than over a socket, and `tls.connect` is the \
             socket one");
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

        // The peer's certificate, which is nineteen fields. The note this
        // replaces said no record could hold them because the field set
        // differed per algorithm; measured against node it does not. Every one
        // of the nineteen is an own key on every certificate, in one order,
        // and what differs is the values: `modulus` and `exponent` are strings
        // for an RSA key and undefined for an EC one, `asn1Curve` and
        // `nistCurve` the other way round. So one interned shape is exact.
        //
        // Not a record, for the reason `http2.getDefaultSettings` is not: `ca`
        // is a boolean and a record's fields are every one eight bytes. The
        // shape is interned at the call and built in the lowering, a field at
        // a time, so a program that reads one field links one accessor.
        opt0 getPeerCertificate(Bool) -> _ from peer_cert_ty =
            Lower::Custom(crate::build::lower::tls::peer_certificate);
        // Renegotiation does not exist in TLS 1.3, and where 1.2 is negotiated
        // it is the attack surface RFC 7627 and RFC 5746 were both written
        // about. Node's own answers false and does nothing on a 1.3 session.
        fn renegotiate(Opts, Str) -> Bool = Lower::Refused(
            "TLS 1.3 removed renegotiation and 1.2 is this build's floor, so the \
             name has nothing to do on a session that got that far. A new \
             session is `tls.connect` again; a new key on the same one is what \
             1.3 does by itself");
    }

    "SecureContext.prototype" {
        // Nothing to ask a context: it is what a connection is made from and
        // holds no state a program can see. Node's own answers the object that
        // was passed to `createSecureContext`, which is the argument the
        // program still has.
        prop options() -> _ = Lower::Refused(
            "a secure context here holds no state a program can read: it is what \
             a connection is made from. Node answers the object that was passed \
             to `createSecureContext`, which is the object the caller wrote");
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
    if let Some(host) = r.args().get(1)
        && !matches!(host.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
    {
        return Err(format!("`connect`'s host is a string, and this is a `{host}`"));
    }
    check_options(r, 2, "connect")?;
    Ok(Ty::Promise(Arc::new(Ty::TlsSocket)))
}

/// The nineteen fields node's `getPeerCertificate()` answers, in node's own
/// enumeration order, which is what `console.log` and `JSON.stringify` print.
///
/// Every one is an own key on every certificate. What differs per algorithm is
/// the value: `modulus` and `exponent` are strings for an RSA key and
/// undefined for an EC one, `asn1Curve` and `nistCurve` the reverse. A field
/// that can be undefined is what gives the layout a presence word, and every
/// bit of it is set here, because node writes all nineteen keys whether or not
/// the value is undefined and `Object.keys` lists them.
pub const CERT_FIELDS: &[(&str, CertField)] = &[
    ("subject", CertField::Name),
    ("issuer", CertField::Name),
    ("subjectaltname", CertField::Str),
    ("infoAccess", CertField::Access),
    ("ca", CertField::Bool),
    ("modulus", CertField::OptStr),
    ("exponent", CertField::OptStr),
    ("pubkey", CertField::Bytes),
    ("bits", CertField::Num),
    ("valid_from", CertField::Str),
    ("valid_to", CertField::Str),
    ("fingerprint", CertField::Str),
    ("fingerprint256", CertField::Str),
    ("fingerprint512", CertField::Str),
    ("ext_key_usage", CertField::Strs),
    ("serialNumber", CertField::Str),
    ("raw", CertField::Bytes),
    ("asn1Curve", CertField::OptStr),
    ("nistCurve", CertField::OptStr),
];

/// What one of those nineteen holds.
#[derive(Clone, Copy, PartialEq)]
pub enum CertField {
    Str,
    /// A string for one kind of key and undefined for the other.
    OptStr,
    Num,
    Bool,
    /// The DER, as the `Buffer` node hands over.
    Bytes,
    /// `ext_key_usage`, which is the OIDs as dotted numbers.
    Strs,
    /// A distinguished name: a null-prototype object whose values are a string,
    /// or an array of them where the name carried the attribute twice. That is
    /// `querystring.parse`'s rule and `unknown` is the same encoding.
    Name,
    /// `infoAccess`, whose values are always arrays.
    Access,
}

impl CertField {
    pub fn ty(self) -> Ty {
        match self {
            CertField::Str => Ty::Str,
            CertField::OptStr => Ty::Opt(Arc::new(Ty::Str), crate::ty::Nullish::UNDEF),
            CertField::Num => Ty::Num,
            CertField::Bool => Ty::Bool,
            CertField::Bytes => Ty::TypedArray(crate::ty::Prim::U8B),
            CertField::Strs => Ty::Array(Arc::new(Ty::Str)),
            CertField::Name => Ty::Dict(Arc::new(Ty::Unknown)),
            CertField::Access => Ty::Dict(Arc::new(Ty::Array(Arc::new(Ty::Str)))),
        }
    }

    /// The helper that answers it, and the extra argument where it takes one.
    pub fn helper(self, name: &str) -> (&'static str, Option<f64>) {
        match name {
            "subject" => ("ts_tls_cert_subject", None),
            "issuer" => ("ts_tls_cert_issuer", None),
            "subjectaltname" => ("ts_tls_cert_altname", None),
            "infoAccess" => ("ts_tls_cert_info_access", None),
            "ca" => ("ts_tls_cert_ca", None),
            "modulus" => ("ts_tls_cert_modulus", None),
            "exponent" => ("ts_tls_cert_exponent", None),
            "pubkey" => ("ts_tls_cert_pubkey", None),
            "bits" => ("ts_tls_cert_bits", None),
            "valid_from" => ("ts_tls_cert_valid_from", None),
            "valid_to" => ("ts_tls_cert_valid_to", None),
            "fingerprint" => ("ts_tls_cert_fingerprint", Some(1.0)),
            "fingerprint256" => ("ts_tls_cert_fingerprint", Some(256.0)),
            "fingerprint512" => ("ts_tls_cert_fingerprint", Some(512.0)),
            "ext_key_usage" => ("ts_tls_cert_ext_key_usage", None),
            "serialNumber" => ("ts_tls_cert_serial", None),
            "raw" => ("ts_tls_cert_raw", None),
            "asn1Curve" => ("ts_tls_cert_asn1_curve", None),
            "nistCurve" => ("ts_tls_cert_nist_curve", None),
            _ => ("", None),
        }
    }
}

/// The shape `getPeerCertificate` answers, interned at the call.
///
/// The `detailed` argument is refused rather than ignored. Node's detailed form
/// adds `issuerCertificate`, which is a certificate holding a certificate up to
/// a self-signed one that points at itself, and a shape that contains itself is
/// not a type this compiler has. Answering the flat object for both would be a
/// program silently missing the chain it asked for.
pub(super) fn peer_cert_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    use crate::infer::Field;
    use crate::ty::Repr;
    // `detailed` decides the *field set*, so it would have to be readable here
    // and it is not: a boolean argument arrives as `boolean` whether it was
    // written `true`, written `false` or computed. So the argument is refused
    // rather than half of it, and the message names what `true` would have
    // added, that being the one a program means when it passes anything.
    if let Some(arg) = r.args().first() {
        if !arg.inner().is_bool() {
            return Err(format!("`getPeerCertificate` takes a boolean, and this is a `{arg}`"));
        }
        return Err(
            "`getPeerCertificate(true)` adds `issuerCertificate`, a certificate \
             holding a certificate up to a self-signed one that points at itself, \
             and a shape that contains itself is not a type this compiler has. \
             The argument decides the field set and arrives here as `boolean` \
             whichever way it was written, so `getPeerCertificate()` with none is \
             the flat object"
                .into(),
        );
    }
    let fields = CERT_FIELDS
        .iter()
        .map(|(n, f)| Field { optional: false, name: (*n).into(), ty: f.ty(), repr: Repr::F64 })
        .collect();
    Ok(Ty::Shape(r.intern_shape(fields)))
}

/// `checkServerIdentity(host, cert)`, whose second argument is the object
/// `getPeerCertificate()` answers.
///
/// The rule is here for the reason every `Opts` here has one: a member
/// declaring one and having no rule has its argument checked against
/// `unknown`, which widens the object and everything in it, and the lowering
/// reads two of its fields.
///
/// Node answers `undefined` where the name matches and an `Error` carrying the
/// reason where it does not, which is what `if (err) throw err` is written
/// against, so this answers the same two.
fn identity_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => {}
        Some(other) => {
            return Err(format!("`checkServerIdentity` takes a host, and this is a `{other}`"))
        }
        None => return Err("`checkServerIdentity` needs a host".into()),
    }
    let Some(arg) = r.args().get(1) else {
        return Err("`checkServerIdentity` needs the certificate".into());
    };
    let Ty::Shape(i) = arg.inner() else {
        return Err(format!(
            "`checkServerIdentity` takes the object `getPeerCertificate()` answers, \
             and this is a `{arg}`"
        ));
    };
    let fields = r.fields_of(*i);
    for want in ["subjectaltname", "subject"] {
        if !fields.iter().any(|f| f.name == want) {
            return Err(format!(
                "`checkServerIdentity` reads the certificate's `{want}`, and this \
                 object has none: `getPeerCertificate()` is what answers one"
            ));
        }
    }
    Ok(Ty::Opt(Arc::new(Ty::Class("Error".into())), crate::ty::Nullish::UNDEF))
}
