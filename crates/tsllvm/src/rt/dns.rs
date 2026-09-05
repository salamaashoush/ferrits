//! `node:dns`. The lookup half, which is `getaddrinfo` on a pool thread.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The third argument is the counting pair for the record shape, emitted by
    // the compiler at the call. This side cannot name a shape: the id is
    // interning order and varies per program, so the operations travel as an
    // argument and the runtime treats them as opaque.
    rt("ts_dns_lookup", "ptr", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `getnameinfo`, on the pool for the reason `lookup` is: it blocks on the
    // platform's own tables and its resolver.
    rt("ts_dns_lookup_service", "ptr", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // What `lookup(host, { all: true })` will call. Declared and unused
    // until a member can take an options object; the alternative was a name
    // node does not have, which is a program that runs nowhere else.
    rt("ts_dns_lookup_all", "ptr", &["ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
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
