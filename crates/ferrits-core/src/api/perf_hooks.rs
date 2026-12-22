//! `node:perf_hooks`, and the `performance` global that is the same object.
//!
//! Two readings of two clocks. `now()` is the monotonic one in milliseconds
//! since this process started, so setting the system time cannot move it, and
//! `timeOrigin` is the wall clock at that same instant, so the two added
//! together are `Date.now()`. Node reads both once at startup for exactly that
//! reason and so does `runtime/sys.c`.
//!
//! The surface is written twice because it is reachable two ways: as the
//! global node has, with no import, and as `perf_hooks.performance` after one.
//! `path` and `path.posix` are the same shape of thing and are written out
//! twice for the same reason.
//!
//! The user timing half is a buffer of entries and seven members over it.
//! `PerformanceEntry` is a builtin type rather than a record because node
//! prints `PerformanceMark { name: 'a', ... }` and a record here prints as a
//! plain object: a record would be a divergence in the one printing that shows
//! it, and a type is refused by `console.log` instead, which is what `Dirent`
//! already does.
//!
//! Node has three classes, `PerformanceEntry`, `PerformanceMark` and
//! `PerformanceMeasure`, with one surface between them; `entryType` is what
//! tells a mark from a measure and is the only thing a program can ask, so
//! there is one type here and all three names resolve to it.
//!
//! `monitorEventLoopDelay` is the member that is not a reading of a clock: it
//! answers a histogram a timer on the loop feeds, and `histogram.rs` is that
//! histogram's surface.
//!
//! What is left is `Todo` and says why on its line.

use std::sync::Arc;
use super::*;

/// What `performance.timerify(fn, options?)` answers: a wrapped function of the
/// same signature as `fn`.
fn timerify_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(arg) = r.args().first() else {
        return Err("`performance.timerify` needs a function to wrap".into());
    };
    if let Ty::Fn(f) = arg.inner() {
        return Ok(Ty::Fn(Arc::clone(f)));
    }
    Err(format!(
        "`performance.timerify` takes a function, and this is a `{}`",
        r.show(arg)
    ))
}

/// What all three shapes of `eventLoopUtilization` answer, which is also what
/// the two optional arguments are: a reading is compared with a reading.
fn elu_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "Elu")
}

fn node_timing_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "NodeTiming")
}

fn perf_json_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "PerfJson")
}

members! {
    "performance" {
        fn now() -> Num = Lower::Rt("ts_perf_now", &[]);
        prop timeOrigin() -> Num = Lower::Rt("ts_perf_time_origin", &[]);

        // The instant, and a name for it. Node answers the entry, so a
        // program may read the `startTime` it was given without going back to
        // the buffer for it.
        //
        // `detail` is refused: it carries a value of the program's own into
        // an entry, and what would read it back out is a `detail` property
        // whose type is whatever was written at some other call.
        fn mark(Str) -> PerfEntry = Lower::Rt("ts_perf_mark", &[At(0)]);
        // The span between two marks, or from one until now, or the whole
        // process where neither was named. All three are node's, and a mark
        // that was never set is node's `SyntaxError` naming it.
        opt1 measure(Str, Str, Str) -> PerfEntry =
            Lower::Rt("ts_perf_measure", &[At(0), AtOr(1, U), AtOr(2, U)]);
        // The name is optional and its absence means every one of them,
        // which is what the null the runtime reads says.
        opt0 clearMarks(Str) -> Void =
            Lower::Rt("ts_perf_clear_marks", &[AtOr(0, U)]);
        opt0 clearMeasures(Str) -> Void =
            Lower::Rt("ts_perf_clear_measures", &[AtOr(0, U)]);
        // Sorted by `startTime` rather than by when they were made, which is
        // node's answer: a measure takes its start mark's instant, so it comes
        // out ahead of a mark made after that one.
        fn getEntries() -> [PerfEntry] = Lower::Rt("ts_perf_entries", &[]);
        opt1 getEntriesByName(Str, Str) -> [PerfEntry] =
            Lower::Rt("ts_perf_entries_by_name", &[At(0), AtOr(1, U)]);
        fn getEntriesByType(Str) -> [PerfEntry] =
            Lower::Rt("ts_perf_entries_by_type", &[At(0)]);
        // The loop's own accounting, which the loop keeps now: the instant
        // either side of every wait it takes, which is what libuv's
        // `uv_metrics_idle_time` is and what node reads for this.
        //
        // Three shapes at one name, and the runtime reads which from what it
        // was handed: nothing is the whole loop so far, one reading is what
        // has happened since it, and two is the span between them with the
        // later one first.
        opt0 eventLoopUtilization(_, _) -> _ from elu_ty =
            Lower::Custom(crate::build::lower::process::elu);
        prop nodeTiming() -> _ from node_timing_ty =
            Lower::Rt("ts_perf_node_timing", &[Ops]);
        fn toJSON() -> _ from perf_json_ty =
            Lower::Rt("ts_perf_to_json", &[Ops, OpsOf("NodeTiming"), OpsOf("Elu")]);
        opt0 clearResourceTimings(Str) -> Void =
            Lower::Rt("ts_perf_clear_resource_timings", &[AtOr(0, U)]);
        fn setResourceTimingBufferSize(Num) -> Void =
            Lower::Rt("ts_perf_set_resource_timing_buffer_size", &[At(0)]);
        opt1 markResourceTiming(_, _, _, _, _, _, _, _) -> PerfEntry =
            Lower::Custom(crate::build::lower::process::mark_resource_timing);
        prop onresourcetimingbufferfull() -> (Null<(Fn() -> Void)>) =
            Lower::Rt("ts_perf_get_onbufferfull", &[]);
        set onresourcetimingbufferfull((Null<(Fn() -> Void)>)) -> Void =
            Lower::Rt("ts_perf_set_onbufferfull", &[At(0)]);
        opt1 timerify(_, _) -> _ from timerify_ty =
            Lower::Custom(crate::build::lower::process::timerify);
    }

    "perf_hooks.performance" {
        fn now() -> Num = Lower::Rt("ts_perf_now", &[]);
        prop timeOrigin() -> Num = Lower::Rt("ts_perf_time_origin", &[]);

        fn mark(Str) -> PerfEntry = Lower::Rt("ts_perf_mark", &[At(0)]);
        opt1 measure(Str, Str, Str) -> PerfEntry =
            Lower::Rt("ts_perf_measure", &[At(0), AtOr(1, U), AtOr(2, U)]);
        // The name is optional and its absence means every one of them,
        // which is what the null the runtime reads says.
        opt0 clearMarks(Str) -> Void =
            Lower::Rt("ts_perf_clear_marks", &[AtOr(0, U)]);
        opt0 clearMeasures(Str) -> Void =
            Lower::Rt("ts_perf_clear_measures", &[AtOr(0, U)]);
        fn getEntries() -> [PerfEntry] = Lower::Rt("ts_perf_entries", &[]);
        opt1 getEntriesByName(Str, Str) -> [PerfEntry] =
            Lower::Rt("ts_perf_entries_by_name", &[At(0), AtOr(1, U)]);
        fn getEntriesByType(Str) -> [PerfEntry] =
            Lower::Rt("ts_perf_entries_by_type", &[At(0)]);
        opt0 eventLoopUtilization(_, _) -> _ from elu_ty =
            Lower::Custom(crate::build::lower::process::elu);
        prop nodeTiming() -> _ from node_timing_ty =
            Lower::Rt("ts_perf_node_timing", &[Ops]);
        fn toJSON() -> _ from perf_json_ty =
            Lower::Rt("ts_perf_to_json", &[Ops, OpsOf("NodeTiming"), OpsOf("Elu")]);
        opt0 clearResourceTimings(Str) -> Void =
            Lower::Rt("ts_perf_clear_resource_timings", &[AtOr(0, U)]);
        fn setResourceTimingBufferSize(Num) -> Void =
            Lower::Rt("ts_perf_set_resource_timing_buffer_size", &[At(0)]);
        opt1 markResourceTiming(_, _, _, _, _, _, _, _) -> PerfEntry =
            Lower::Custom(crate::build::lower::process::mark_resource_timing);
        prop onresourcetimingbufferfull() -> (Null<(Fn() -> Void)>) =
            Lower::Rt("ts_perf_get_onbufferfull", &[]);
        set onresourcetimingbufferfull((Null<(Fn() -> Void)>)) -> Void =
            Lower::Rt("ts_perf_set_onbufferfull", &[At(0)]);
        opt1 timerify(_, _) -> _ from timerify_ty =
            Lower::Custom(crate::build::lower::process::timerify);
    }

    // What the two answer, and what the three `getEntries` members hand back.
    // Four properties and nothing else: node's `detail` carries a value of the
    // program's own, which is a type written at some other call, and node's
    // `toJSON` on an entry is that object.
    "PerformanceEntry.prototype" {
        prop name() -> Str = Lower::Rt("ts_perf_entry_name", &[Recv]);
        // `"mark"` or `"measure"`, which is what tells node's two classes
        // apart and is the only thing a program can ask about which it is.
        prop entryType() -> Str = Lower::Rt("ts_perf_entry_type", &[Recv]);
        // Milliseconds since `timeOrigin`, on the same clock `now()` reads.
        prop startTime() -> Num = Lower::Rt("ts_perf_entry_start", &[Recv]);
        // Zero for a mark, which is node's answer rather than an absence.
        prop duration() -> Num = Lower::Rt("ts_perf_entry_duration", &[Recv]);
    }

    "perf_hooks" {
        // A timer every `resolution` milliseconds, ten where none is written,
        // and a histogram of the gaps between its ticks.
        // `importHistogram`, `createHistogram`, `createSlidingWindowHistogram`,
        // `timerify`, `constants`, etc. live in `lib/node/perf_hooks.ts`.
        opt0 monitorEventLoopDelay(Opts) -> IntervalHistogram =
            Lower::Custom(crate::build::lower::histogram::monitor);
    }
}
