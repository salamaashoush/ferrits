// `perf_hooks.monitorEventLoopDelay`, which answers a histogram a timer on the
// loop feeds: every `resolution` milliseconds it records how long it has been
// since its last tick, in nanoseconds.
//
// No gap is printed, because a gap is different every run. What is printed is
// what has to be true of one, and everything about the histogram that is not a
// gap at all: what an empty one answers, what `enable` and `disable` answer,
// the bucket a reading is rounded to, and the errors for a period or a
// percentile it will not take.
//
// Nothing here is bounded from above, a loaded machine being free to hold the
// loop for as long as it likes. What the waits rely on is order: a timer due
// first fires first, so a tick that was due before a wait has happened by the
// time the wait is over.
import { monitorEventLoopDelay } from "node:perf_hooks";
import type { IntervalHistogram } from "node:perf_hooks";

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

// Holds the loop up for at least `ms`, which is the thing being measured.
function block(ms: number): void {
  const until = performance.now() + ms;
  while (performance.now() < until) {}
}

function readings(h: IntervalHistogram): string {
  return [h.count, h.min, h.max, h.mean, h.stddev, h.exceeds, h.percentile(50), h.percentile(100)].join(" ");
}

function refused(label: string, run: () => unknown): void {
  try {
    run();
    console.log(label, "was taken");
  } catch (error) {
    const e = error as { name?: string; code?: string; message?: string };
    console.log(label, error instanceof RangeError, e.name, e.code, e.message);
  }
}

// Before anything is recorded. The smallest value is the largest a 64-bit
// integer holds, which a double rounds up, and every percentile of nothing is
// the top of the first bucket: 511, one below the 512 nanoseconds a bucket is
// wide at this end.
const empty = monitorEventLoopDelay();
console.log(readings(empty));
console.log(empty.minBigInt, empty.maxBigInt, empty.countBigInt, empty.exceedsBigInt, empty.percentileBigInt(50));
console.log(empty.percentiles, empty.percentiles.get(100), empty.percentiles === empty.percentiles);

// Each answers whether it changed anything.
console.log(empty.enable(), empty.enable(), empty.disable(), empty.disable());
console.log(empty.reset(), readings(empty));

// The period is a whole number of milliseconds from one up, ten where none is
// written, and a percentile is above zero and at most a hundred.
const zero = 0;
refused("resolution 0", () => monitorEventLoopDelay({ resolution: 0 }));
refused("resolution 1.5", () => monitorEventLoopDelay({ resolution: 1.5 }));
refused("resolution -1", () => monitorEventLoopDelay({ resolution: -1 }));
refused("resolution NaN", () => monitorEventLoopDelay({ resolution: NaN }));
refused("resolution Infinity", () => monitorEventLoopDelay({ resolution: Infinity }));
refused("resolution 2 ** 53", () => monitorEventLoopDelay({ resolution: 2 ** 53 }));
refused("resolution 1e21", () => monitorEventLoopDelay({ resolution: 1e21 }));
refused("resolution undefined", () => monitorEventLoopDelay({ resolution: undefined }));
refused("resolution 2 ** 53 - 1", () => monitorEventLoopDelay({ resolution: 2 ** 53 - 1 }));
refused("percentile 0", () => empty.percentile(0));
refused("percentile -0", () => empty.percentile(-zero));
refused("percentile 100.5", () => empty.percentile(100.5));
refused("percentile NaN", () => empty.percentile(NaN));
refused("percentile 5e9", () => empty.percentileBigInt(5e9));
refused("percentile 1e-300", () => empty.percentile(1e-300));

// Reached through `process.getBuiltinModule` as well as through an import, and
// optional, which is how a program that only sometimes measures holds one.
const measuring = process.argv.length > 0;
const lag = measuring
  ? (process.getBuiltinModule("node:perf_hooks") as typeof import("node:perf_hooks")).monitorEventLoopDelay({
      resolution: 1,
    })
  : undefined;
console.log(lag?.enable(), lag?.count);

async function main(): Promise<void> {
  if (!lag) return;
  // The first tick has nothing before it to measure from and records nothing.
  // The one after the loop was held records at least the hold.
  await sleep(20);
  block(30);
  await sleep(20);
  console.log(lag.disable(), lag.count > 0, lag.max >= 30e6, lag.exceeds);
  console.log(lag.min <= lag.mean, lag.mean <= lag.max, lag.stddev >= 0);
  console.log(lag.percentile(50) <= lag.percentile(99), lag.percentile(99) <= lag.max, lag.percentile(100) === lag.max);

  // A reading is a bucket's edge and not the gap itself: `min` the bottom of
  // one, `max` and a percentile the top of one. A bucket is 512 nanoseconds
  // wide at the bottom and twice as wide each time the value doubles past
  // 2 ** 20, which is 16384 by thirty milliseconds.
  console.log(lag.min % 512, (lag.max + 1) % 16384, (lag.percentile(50) + 1) % 512);
  console.log(BigInt(lag.min) === lag.minBigInt, BigInt(lag.max) === BigInt(lag.maxBigInt));
  console.log(BigInt(lag.count) === lag.countBigInt, BigInt(lag.percentile(75)) === lag.percentileBigInt(75));

  // The distribution, from the bottom of the smallest bucket to 100.
  const steps = [...lag.percentiles];
  const last = steps[steps.length - 1];
  console.log(steps[0]?.[0], steps[0]?.[1] === lag.min, last?.[0]);
  console.log(steps.every(([at, value], i) => value % 512 === 0 && (i === 0 || at > (steps[i - 1]?.[0] ?? at))));

  // Disabled, it records nothing however long the loop turns.
  const counted = lag.count;
  await sleep(60);
  console.log(lag.count === counted);

  // The last tick is remembered across a `disable`, so the first tick after
  // an `enable` records the whole time in between.
  console.log(lag.enable());
  await sleep(10);
  console.log(lag.disable(), lag.max >= 60e6, (lag.max + 1) % 32768);

  // The period is kept in 32 bits, so one past 2 ** 31 is what its low bits
  // say: a tick every millisecond, one tick at each `enable`, or none at all.
  const wrapped = monitorEventLoopDelay({ resolution: 2 ** 32 + 1 });
  const once = monitorEventLoopDelay({ resolution: 2 ** 32 });
  const never = monitorEventLoopDelay({ resolution: 2 ** 31 });
  console.log(wrapped.enable(), once.enable(), never.enable());
  await sleep(20);
  console.log(once.count, never.count);

  // One tick at a time is what shows `reset` forgetting the last tick as well
  // as the counts: the tick after one has nothing to measure from again.
  console.log(once.disable(), once.enable());
  await sleep(20);
  console.log(once.count, wrapped.count > 0);

  // One sample is one bucket: `min` its bottom, `max` and every percentile its
  // top, the mean its middle, and no spread.
  console.log(once.mean === (once.min + once.max + 1) / 2, once.stddev, once.percentile(1) === once.max);
  console.log([...once.percentiles.keys()].join(), [...once.percentiles.values()].every((v) => v === once.min));
  once.reset();
  console.log(once.disable(), once.enable(), readings(once));
  await sleep(20);
  console.log(once.count);
  console.log(once.disable(), once.enable());
  await sleep(20);
  console.log(once.count, never.count, never.disable());

  // Still sampling when the program runs out of other work, which ends it: the
  // timer is not one the loop waits for.
  console.log(lag.enable(), wrapped.disable());
}

main();
