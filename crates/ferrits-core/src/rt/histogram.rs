//! `perf_hooks.monitorEventLoopDelay`'s histogram.
//!
//! Every one is `LOOP`, the unit being one that leaves a timer on the loop.
//! The timer is never one the loop waits for, so what the flag buys a program
//! that only samples is the look at the timer list as it ends, which is where
//! a timer `disable` cancelled is given back.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_histogram_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The period, or the NaN an optional number is where none was written.
    // Throws node's `RangeError` for one that is not a whole number from one
    // up.
    rt("ts_histogram_interval", "ptr", &["double"], Flag::LOOP),
    rt("ts_histogram_enable", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_disable", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_reset", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_count", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_exceeds", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_min", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_max", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_mean", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_stddev", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The two that take a percentile throw node's `RangeError` for one outside
    // `(0, 100]`.
    rt("ts_histogram_percentile", "double", &["ptr", "double"], Flag::LOOP),
    rt("ts_histogram_percentiles", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_count_big", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_exceeds_big", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_min_big", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_max_big", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_percentile_big", "ptr", &["ptr", "double"], Flag::LOOP),
    rt("ts_histogram_percentiles_big", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_histogram_to_json", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
];
