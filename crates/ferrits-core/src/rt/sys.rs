//! `runtime/sys.c` performance resource timing helpers.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_perf_clear_resource_timings", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_set_resource_timing_buffer_size", "void", &["double"], Flag::NOUNWIND),
    rt("ts_perf_get_onbufferfull", "ptr", &[], Flag::NOUNWIND),
    rt("ts_perf_set_onbufferfull", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_mark_resource", "ptr", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_perf_record_function", "ptr", &["ptr", "double", "double"], Flag::NOUNWIND),
];
