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
//! Everything past the clock is `Todo` and says why on its line. `mark`,
//! `measure` and the three `getEntries` members are one mechanism, a buffer of
//! entry objects with an observer over it, which is a type rather than a
//! member that happens to be missing.

use super::*;

members! {
    "performance" {
        fn now() -> Num = Lower::Rt("ts_perf_now", &[]);
        prop timeOrigin() -> Num = Lower::Rt("ts_perf_time_origin", &[]);

        opt1 mark(Str, Opts) -> _ = Lower::Todo;
        opt1 measure(Str, Str, Str) -> _ = Lower::Todo;
        fn clearMarks(Str) -> Void = Lower::Todo;
        fn clearMeasures(Str) -> Void = Lower::Todo;
        fn getEntries() -> _ = Lower::Todo;
        fn getEntriesByName(Str) -> _ = Lower::Todo;
        fn getEntriesByType(Str) -> _ = Lower::Todo;
        // The loop's own accounting, which this loop does not keep:
        // `pump_once` measures nothing about how long it spent idle, and
        // answering a made-up utilisation would be worse than saying so.
        opt0 eventLoopUtilization(_, _) -> _ = Lower::Todo;
        prop nodeTiming() -> _ = Lower::Todo;
        fn toJSON() -> _ = Lower::Todo;
    }

    "perf_hooks.performance" {
        fn now() -> Num = Lower::Rt("ts_perf_now", &[]);
        prop timeOrigin() -> Num = Lower::Rt("ts_perf_time_origin", &[]);

        opt1 mark(Str, Opts) -> _ = Lower::Todo;
        opt1 measure(Str, Str, Str) -> _ = Lower::Todo;
        fn clearMarks(Str) -> Void = Lower::Todo;
        fn clearMeasures(Str) -> Void = Lower::Todo;
        fn getEntries() -> _ = Lower::Todo;
        fn getEntriesByName(Str) -> _ = Lower::Todo;
        fn getEntriesByType(Str) -> _ = Lower::Todo;
        opt0 eventLoopUtilization(_, _) -> _ = Lower::Todo;
        prop nodeTiming() -> _ = Lower::Todo;
        fn toJSON() -> _ = Lower::Todo;
    }

    "perf_hooks" {
        // Declared and not built, and each needs a type rather than a body: an
        // event loop delay monitor and a histogram are objects with a surface
        // of their own, and `PerformanceObserver` is a class.
        fn monitorEventLoopDelay(Opts) -> _ = Lower::Todo;
        fn createHistogram(Opts) -> _ = Lower::Todo;
    }
}
