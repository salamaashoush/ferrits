//! What `perf_hooks.monitorEventLoopDelay` answers, which node's own types
//! call an `IntervalHistogram`.
//!
//! A timer on the loop and a histogram of the gaps between its ticks, in
//! nanoseconds. `runtime/histogram.c` is both halves and says why the buckets
//! are HdrHistogram's: every reading here is rounded by them, so an empty one's
//! fiftieth percentile is 511 and its `min` is the largest 64-bit integer.
//!
//! The timer never keeps a program up, and a histogram nothing holds any more
//! stops sampling. Node's samples until its collector reaches it, which
//! nothing can observe.
//!
//! A builtin type rather than a record for the reason `PerformanceEntry` is
//! one: node prints `Histogram { min: ..., percentiles: Map(1) { ... } }`, and
//! a type is refused by `console.log` where a record would print as a plain
//! object.
//!
//! The `BigInt` readings answer a `bigint`, which is what node answers.
//! `@types/node` declares `maxBigInt` a `number`; the table decides what is
//! compiled, so here it is the type the value has.
//!
//! What is declared and not built: `percentilesBigInt`, which node keys by
//! `number` where its declaration says `bigint`, and the statistics node 26
//! added, which `@types/node` does not declare yet.

use super::*;

members! {
    "IntervalHistogram.prototype" {
        // Each answers whether it changed anything: `enable` on one that is
        // already sampling is `false` and starts no second timer.
        fn enable() -> Bool = Lower::Rt("ts_histogram_enable", &[Recv]);
        fn disable() -> Bool = Lower::Rt("ts_histogram_disable", &[Recv]);
        // Forgets the last tick as well as the counts, so the first tick after
        // one records nothing. A `disable` does not: the tick after the next
        // `enable` records the whole time in between.
        fn reset() -> Void = Lower::Rt("ts_histogram_reset", &[Recv]);

        prop count() -> Num = Lower::Rt("ts_histogram_count", &[Recv]);
        prop exceeds() -> Num = Lower::Rt("ts_histogram_exceeds", &[Recv]);
        prop min() -> Num = Lower::Rt("ts_histogram_min", &[Recv]);
        prop max() -> Num = Lower::Rt("ts_histogram_max", &[Recv]);
        // Both `NaN` until something is recorded.
        prop mean() -> Num = Lower::Rt("ts_histogram_mean", &[Recv]);
        prop stddev() -> Num = Lower::Rt("ts_histogram_stddev", &[Recv]);
        // Above zero and at most a hundred, or node's `RangeError`.
        fn percentile(Num) -> Num =
            Lower::Rt("ts_histogram_percentile", &[Recv, At(0)]);
        // A new `Map` at each read, keyed 0, 50, 75, 87.5 and on, and 100.
        prop percentiles() -> (Map<Num, Num>) =
            Lower::Rt("ts_histogram_percentiles", &[Recv]);

        prop countBigInt() -> BigInt = Lower::Rt("ts_histogram_count_big", &[Recv]);
        prop exceedsBigInt() -> BigInt =
            Lower::Rt("ts_histogram_exceeds_big", &[Recv]);
        prop minBigInt() -> BigInt = Lower::Rt("ts_histogram_min_big", &[Recv]);
        prop maxBigInt() -> BigInt = Lower::Rt("ts_histogram_max_big", &[Recv]);
        fn percentileBigInt(Num) -> BigInt =
            Lower::Rt("ts_histogram_percentile_big", &[Recv, At(0)]);
        prop percentilesBigInt() -> (Map<Num, BigInt>) =
            Lower::Rt("ts_histogram_percentiles_big", &[Recv]);

        fn toJSON() -> _ from histogram_json_ty =
            Lower::Rt("ts_histogram_to_json", &[Recv, Ops]);
        prop skewness() -> Num = Lower::Todo;
        prop kurtosis() -> Num = Lower::Todo;
        prop ewmaMean() -> Num = Lower::Todo;
        prop ewmaStddev() -> Num = Lower::Todo;
        prop ewmaErrorRate() -> Num = Lower::Todo;
        fn cdf(Num) -> Num = Lower::Todo;
        fn ccdf(Num) -> Num = Lower::Todo;
        fn countAt(Num) -> Num = Lower::Todo;
        fn burnRate(Num) -> Num = Lower::Todo;
        opt0 meanCI(Opts) -> _ = Lower::Todo;
        opt1 percentileCI(Num, Opts) -> _ = Lower::Todo;
        fn percentilesAt([Num]) -> (Map<Num, Num>) = Lower::Todo;
        fn linearBuckets(Num) -> (Map<Num, Num>) = Lower::Todo;
        fn logBuckets(Num, Num) -> (Map<Num, Num>) = Lower::Todo;
        opt0 qrde(Opts) -> _ = Lower::Todo;
        fn export() -> Bytes = Lower::Todo;
        fn ksTest(IntervalHistogram) -> Num = Lower::Todo;
        opt1 welchTest(IntervalHistogram, Opts) -> _ = Lower::Todo;
        fn mannWhitneyTest(IntervalHistogram) -> _ = Lower::Todo;
        fn cohensD(IntervalHistogram) -> Num = Lower::Todo;
        fn cliffsD(IntervalHistogram) -> Num = Lower::Todo;
    }
}

fn histogram_json_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "HistogramJson")
}
