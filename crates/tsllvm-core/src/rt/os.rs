//! `node:os`.
//!
//! Nothing here can throw except the two that report a kernel refusal, so the
//! rest are `NOUNWIND` and a call to one is an ordinary instruction rather
//! than an invoke with a landing pad behind it.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_os_arch", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_endianness", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_type", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_release", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_version", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_machine", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_hostname", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_homedir", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_tmpdir", "ptr", &[], Flag::NOUNWIND),
    rt("ts_os_totalmem", "double", &[], Flag::NOUNWIND),
    rt("ts_os_freemem", "double", &[], Flag::NOUNWIND),
    rt("ts_os_uptime", "double", &[], Flag::NOUNWIND),
    rt("ts_os_parallelism", "double", &[], Flag::NOUNWIND),
    rt("ts_os_loadavg", "ptr", &[], Flag::NOUNWIND),
    // The two that report what the kernel refused, as a thrown `Error` the way
    // every other failing syscall here does.
    rt("ts_os_get_priority", "double", &["double"], Flag::NONE),
    rt("ts_os_set_priority", "void", &["double", "double", "i64"], Flag::NONE),
    // `ops` is the counting pair the compiler emitted for the shape, and the
    // second is the one for the `times` object each entry holds. Neither side
    // can name a shape, so both travel as arguments.
    rt("ts_os_cpus", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_os_user_info", "ptr", &["ptr"], Flag::NONE),
    rt("ts_os_network_interfaces", "ptr", &["ptr"], Flag::NOUNWIND),
];
