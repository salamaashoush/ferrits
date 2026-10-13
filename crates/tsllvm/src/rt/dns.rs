//! `node:dns`. The lookup half, which is `getaddrinfo` on a pool thread.

use super::{Flag, Rt, f, f3, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The host, the family, the hints and a word of flags the lowering wrote:
    // the order, whether every address is wanted, and which of node's two
    // forms the call is. It throws, which is node's: a family that is not 0,
    // 4 or 6 is an exception at the call in both forms.
    //
    // The last argument is the counting pair for the record shape, emitted by
    // the compiler at the call. This side cannot name a shape: the id is
    // interning order and varies per program, so the operations travel as an
    // argument and the runtime treats them as opaque.
    rt("ts_dns_lookup", "ptr", &["ptr", "double", "double", "i64", "ptr"], Flag::LOOP),
    // `dns.ADDRCONFIG`, `dns.V4MAPPED` and `dns.ALL`: the platform's own
    // `AI_*` numbers, which only the runtime's headers know for the platform
    // being compiled for.
    rt("ts_dns_addrconfig", "double", &[], f3(Flag::NOUNWIND, Flag::LOOP, Flag::PURE)),
    rt("ts_dns_v4mapped", "double", &[], f3(Flag::NOUNWIND, Flag::LOOP, Flag::PURE)),
    rt("ts_dns_all", "double", &[], f3(Flag::NOUNWIND, Flag::LOOP, Flag::PURE)),
    // `getnameinfo`, on the pool for the reason `lookup` is: it blocks on the
    // platform's own tables and its resolver.
    rt("ts_dns_lookup_service", "ptr", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The wire half. One entry for every type that answers strings, with the
    // record type passed as a constant the source never wrote, so six members
    // share one helper and there is one place the query is built.
    rt("ts_dns_query", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dns_query_rec", "ptr", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dns_query_one", "ptr", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dns_reverse", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dns_get_servers", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    // The one member here that throws: node answers an address it cannot
    // read with `ERR_INVALID_IP_ADDRESS` rather than by dropping it.
    rt("ts_dns_set_servers", "void", &["ptr"], Flag::LOOP),
];
