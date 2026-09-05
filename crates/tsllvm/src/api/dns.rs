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
//! The wire half is declared and not built. It is not blocked on anything in
//! the type system: `resolve4` and its neighbours answer strings, and what
//! they need is the resolver itself.

use super::*;

fn lookup_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(record::ty(r, "LookupAddress")?)))
}

fn mx_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(Ty::Array(Box::new(record::ty(r, "Mx")?)))))
}

fn srv_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(Ty::Array(Box::new(record::ty(r, "Srv")?)))))
}

fn service_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(record::ty(r, "ServiceName")?)))
}

// One record rather than a list of one, which is what node answers and what
// makes this the only member here whose promise carries the record itself.
fn soa_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(record::ty(r, "Soa")?)))
}

members! {
    "dns/promises" {
        // Node's second argument is `integer | Object`, and this is the
        // integer form: 0, 4 or 6. The object form carries `all`, `hints` and
        // `verbatim`; a member taking an options object is what that waits on
        // rather than anything about the lookup, and `ts_dns_lookup_all` in
        // the runtime is the half of it that is already written.
        //
        // There is deliberately no member of our own for it. A name node does
        // not have on a module node does have is a second way to spell the
        // same thing, and a program written against it does not run anywhere
        // else.
        //
        // `Ops` is the counting pair for the record, emitted here because the
        // runtime cannot name a shape: the id is interning order and differs
        // between programs.
        opt1 lookup(Str, Num) -> _ from lookup_ty =
            Lower::Rt("ts_dns_lookup", &[At(0), AtOr(1, F(0.0)), Ops]);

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
