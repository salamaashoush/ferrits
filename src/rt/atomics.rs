//! `Atomics`, of which one member needs no threads.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // A non-integer argument is a `TypeError` in node's own words, so this one
    // throws. `given` is whether the caller wrote an argument at all, which a
    // default cannot stand in for: `pause(undefined)` is allowed and
    // `pause(NaN)` is not.
    rt("ts_atomics_pause", "void", &["double", "i32"], Flag::NONE),
];
