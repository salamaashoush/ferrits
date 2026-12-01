//! `node:dns`, whose two halves answer different questions and are not
//! interchangeable.
//!
//! `lookup` is `getaddrinfo`. It answers what this machine is configured to
//! believe, which includes `/etc/hosts` and whatever else nsswitch names, and
//! it is what a program resolving a host in order to connect to it wants.
//! `resolve*` asks the configured nameservers on the wire and none of that
//! applies. Node draws the same line and programs depend on which side they
//! are on, so the two are not one member with a flag.
//!
//! What `lookup` answers is a record, and it is the first thing the runtime
//! lays out that the compiler owns the shape of. `src/api/record.rs` carries
//! why that is sound and what `abi-check` holds it to.
//!
//! `lookup` is in both modules and is one member: `dns.lookup` is
//! `dns/promises`' with a callback on the end, handed the record's two fields
//! or the list of records, and a host that is already an address is answered
//! on the tick queue as node answers it rather than from the pool.
//!
//! The wire half is declared and not built. It is not blocked on anything in
//! the type system: `resolve4` and its neighbours answer strings, and what
//! they need is the resolver itself.

use std::sync::Arc;
use super::*;

/// What a `lookup` wrote after the host, checked, and whether it asked for
/// every address, which is the one option that changes a type.
///
/// `upto` is how many arguments are the promise form's: the callback form
/// has one more and reads the rest exactly as this does.
///
/// The second argument is a family or the options written out at the call.
/// `all`, `verbatim` and `order` have to be written as the literal they are:
/// the first decides what is answered and the other two pick an order the
/// lowering writes into the call, so none of them is a value to carry.
fn lookup_asks(r: &dyn Ret, upto: usize, callback: bool) -> Result<bool, String> {
    let args = r.args();
    let Some(host) = args.first().filter(|_| upto > 0) else {
        return Err("`lookup` needs a host name".into());
    };
    if !host.is_str() {
        return Err(format!("`lookup` takes a host name, and this is a `{}`", r.show(host)));
    }
    if upto > 2 {
        return Err(if callback {
            "`lookup` takes a host name, then optionally a family or its options, then the callback".into()
        } else {
            "`lookup` takes a host name, then optionally a family or its options".into()
        });
    }
    let Some(second) = args.get(1).filter(|_| upto > 1) else { return Ok(false) };
    if second.is_num() {
        return Ok(false);
    }
    let Ty::Shape(shape) = second else {
        return Err(format!(
            "`lookup` takes a family, which is 0, 4 or 6, or its options as an object \
             written out at the call, and this is a `{}`",
            r.show(second)
        ));
    };
    let mut all = false;
    for f in r.fields_of(*shape) {
        let written = r.written_opt(1, &f.name);
        match f.name.as_str() {
            "hints" if f.ty.is_num() => {}
            "family" if f.ty.is_num() => {}
            // Node's callback form reads the two names as well as the three
            // numbers, and its promise form throws for them.
            "family" if callback && matches!(written.as_deref(), Some("IPv4" | "IPv6")) => {}
            "family" if f.ty.is_str() => {
                return Err(if callback {
                    "`lookup`'s `family` is 0, 4 or 6, or `\"IPv4\"` or `\"IPv6\"` written out".into()
                } else {
                    "`lookup`'s `family` is 0, 4 or 6 here: node's `dns/promises` throws for \
                     the string form its callback `lookup` reads"
                        .into()
                });
            }
            "all" => match written.as_deref() {
                Some("true") => all = true,
                Some("false") => {}
                _ => {
                    return Err("`lookup`'s `all` has to be written `true` or `false` at the \
                                call: it decides whether one address is answered or a list"
                        .into());
                }
            },
            "verbatim" if matches!(written.as_deref(), Some("true" | "false")) => {}
            "verbatim" => {
                return Err("`lookup`'s `verbatim` has to be written `true` or `false` at the call".into());
            }
            "order" if matches!(written.as_deref(), Some("verbatim" | "ipv4first" | "ipv6first")) => {}
            "order" => {
                return Err("`lookup`'s `order` is `\"verbatim\"`, `\"ipv4first\"` or \
                            `\"ipv6first\"`, written out at the call"
                    .into());
            }
            "hints" | "family" => {
                return Err(format!(
                    "`lookup`'s `{}` is a number, and this is a `{}`",
                    f.name,
                    r.show(&f.ty)
                ));
            }
            other => {
                return Err(format!(
                    "`lookup` reads `family`, `hints`, `all`, `order` and `verbatim`, and \
                     this object has a `{other}`"
                ));
            }
        }
    }
    Ok(all)
}

/// What `dns.lookup`'s callback is typed against where the arguments ahead of
/// it settle that: `(err, address, family)` after the host alone or after a
/// family.
///
/// After an options object it is the check stage's to say, from the overload
/// `tsc` picks, because which of the two shapes it is depends on `all` and a
/// hint is handed types rather than what was written. The result is `Never`,
/// which is the hint's way of saying the body decides.
fn lookup_params(before: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    let callback = || {
        Ty::Fn(Arc::new(crate::ty::FnTy::new(
            vec![Ty::Class("Error".into()).opt_with(crate::ty::Nullish::NULL), Ty::Str, Ty::Num],
            Ty::Never,
        )))
    };
    let after_family = before.get(1).is_some_and(Ty::is_num);
    vec![Ty::Void, callback(), if after_family { callback() } else { Ty::Void }]
}

/// `dns/promises`' `lookup`: the record, or a list of them where `all` was
/// written `true`.
fn lookup_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let all = lookup_asks(r, r.args().len(), false)?;
    let address = record::ty(r, "LookupAddress")?;
    Ok(Ty::Promise(Arc::new(if all { Ty::Array(Arc::new(address)) } else { address })))
}

/// `dns.lookup`, which answers nothing and hands its callback the outcome:
/// `(err, address, family)`, or `(err, addresses)` where `all` was written
/// `true`.
///
/// The callback is typed by the check stage, from the overload `tsc` picks
/// off the same options, so what is checked here is that the two agree: a
/// parameter the callback declares has to take what it is handed.
fn lookup_callback_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let n = r.args().len();
    let Some(Ty::Fn(callback)) = r.args().last().map(|t| t.inner().clone()) else {
        return Err("`lookup` needs its callback, which is its last argument".into());
    };
    let all = lookup_asks(r, n - 1, true)?;
    let address = record::ty(r, "LookupAddress")?;
    let failure = Ty::Class("Error".into()).opt_with(crate::ty::Nullish::NULL);
    let handed = if all {
        vec![failure, Ty::Array(Arc::new(address))]
    } else {
        vec![failure, Ty::Str, Ty::Num]
    };
    if callback.rest || callback.params.len() > handed.len() {
        return Err(format!(
            "`lookup` hands its callback {}, and this one takes more",
            if all { "`(err, addresses)`" } else { "`(err, address, family)`" }
        ));
    }
    for (got, want) in handed.iter().zip(&callback.params) {
        if !r.compatible(got, want) {
            return Err(format!(
                "`lookup` hands its callback a `{}` here, and this parameter is a `{}`",
                r.show(got),
                r.show(want)
            ));
        }
    }
    Ok(Ty::Void)
}

fn mx_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(Ty::Array(Arc::new(record::ty(r, "Mx")?)))))
}

fn srv_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(Ty::Array(Arc::new(record::ty(r, "Srv")?)))))
}

fn service_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(record::ty(r, "ServiceName")?)))
}

// One record rather than a list of one, which is what node answers and what
// makes this the only member here whose promise carries the record itself.
fn soa_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(record::ty(r, "Soa")?)))
}

members! {
    // The callback half, which is node's older spelling of the same module.
    "dns" {
        // `lookup(hostname[, family | options], callback)`, three arities
        // over two callback shapes, which a parameter list cannot say: the
        // rule reads what was written and the lowering is `dns/promises`' own
        // with the callback as its reaction, so the two forms cannot come to
        // disagree about what an option means.
        opt2 lookup(Str, _, _) -> _ hint lookup_params from lookup_callback_ty =
            Lower::Custom(crate::build::lower::dns::lookup_callback);

        // `getaddrinfo`'s flags, the three node lets a program pass as
        // `hints`. Read from the runtime rather than written here: the number
        // is the platform's, Linux and Darwin disagreeing about all three,
        // and the platform is the one being compiled for, whose headers the
        // runtime was built against and whose `getaddrinfo` it calls. A
        // `#[cfg]` on this line would be the compiler's own host instead.
        prop ADDRCONFIG() -> Num = Lower::Value("ts_dns_addrconfig");
        prop V4MAPPED() -> Num = Lower::Value("ts_dns_v4mapped");
        prop ALL() -> Num = Lower::Value("ts_dns_all");
    }

    "dns/promises" {
        // Node's second argument is `integer | Object`: a family, which is 0,
        // 4 or 6, or the options `family`, `hints`, `all`, `order` and
        // `verbatim`. The rule checks which was written and the lowering
        // reads it, so the declaration says nothing about it.
        //
        // The runtime is handed the counting pair for the record, because it
        // cannot name a shape: the id is interning order and differs between
        // programs.
        opt1 lookup(Str, _) -> _ from lookup_ty =
            Lower::Custom(crate::build::lower::dns::lookup);

        // The wire half. Every one of these asks the configured nameservers
        // and none of them reads the machine's own configuration beyond the
        // server list: the search list and `ndots` belong to `lookup`, which
        // is `getaddrinfo` and applies them itself.
        //
        // Six members over one helper, with the record type passed as a
        // constant the source never wrote. That is what `Arg::Const` is for
        // and it means the query is built in one place rather than six.
        fn resolve4(Str) -> (Promise<[Str]>) =
            Lower::Rt("ts_dns_query", &[At(0), Const(F(1.0))]);
        fn resolve6(Str) -> (Promise<[Str]>) =
            Lower::Rt("ts_dns_query", &[At(0), Const(F(28.0))]);
        fn resolveCname(Str) -> (Promise<[Str]>) =
            Lower::Rt("ts_dns_query", &[At(0), Const(F(5.0))]);
        fn resolveNs(Str) -> (Promise<[Str]>) =
            Lower::Rt("ts_dns_query", &[At(0), Const(F(2.0))]);
        fn resolvePtr(Str) -> (Promise<[Str]>) =
            Lower::Rt("ts_dns_query", &[At(0), Const(F(12.0))]);
        // Node answers an array per record rather than a flat list: one TXT
        // record may carry several character-strings and where they were split
        // is part of what was published.
        fn resolveTxt(Str) -> (Promise<[[Str]]>) =
            Lower::Rt("ts_dns_query", &[At(0), Const(F(16.0))]);
        // A PTR query under `in-addr.arpa` or `ip6.arpa`, which is the whole
        // of what this is.
        fn reverse(Str) -> (Promise<[Str]>) = Lower::Rt("ts_dns_reverse", &[At(0)]);
        fn getServers() -> ([Str]) = Lower::Rt("ts_dns_get_servers", &[]);
        fn setServers([Str]) -> Void = Lower::Rt("ts_dns_set_servers", &[At(0)]);
        // The record-answering half. Each is a row in `src/api/record.rs` and
        // a struct beside it in `runtime/dns.c`, and `Ops` is what carries the
        // pair that releases one: the runtime builds the bytes and can never
        // name the shape it built.
        fn resolveMx(Str) -> _ from mx_ty =
            Lower::Rt("ts_dns_query_rec", &[At(0), Const(F(15.0)), Ops]);
        fn resolveSrv(Str) -> _ from srv_ty =
            Lower::Rt("ts_dns_query_rec", &[At(0), Const(F(33.0)), Ops]);
        fn resolveSoa(Str) -> _ from soa_ty =
            Lower::Rt("ts_dns_query_one", &[At(0), Const(F(6.0)), Ops]);

        // These two are not blocked on the resolver, which reads them both
        // already. They are blocked on the shape being fixed, and neither is.
        //
        // A CAA record's last key is its tag, so node answers `{ critical,
        // type, issue }` for one and `{ critical, type, iodef }` for another.
        // That is a union of layouts rather than a record, and a record with
        // every tag optional would print the absent ones where node prints
        // nothing. NAPTR is the same question asked about `replacement`.
        fn resolveCaa(Str) -> _ = Lower::Todo;
        fn resolveNaptr(Str) -> _ = Lower::Todo;
        // `getnameinfo`, which is the other half of `lookup` rather than
        // anything the resolver does: an address and a port back to a host
        // name and a service name. The address is parsed rather than resolved,
        // which is node's rule too, so a name here is an error rather than a
        // second lookup.
        fn lookupService(Str, Num) -> _ from service_ty =
            Lower::Rt("ts_dns_lookup_service", &[At(0), At(1), Ops]);
    }
}
