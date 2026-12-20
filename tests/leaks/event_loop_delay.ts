// A loop delay histogram made, switched on and let go every turn.
//
//   ./target/release/ferrits build --stats tests/leaks/event_loop_delay.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. A histogram is
// three allocations, and each is let go somewhere else: the object, the
// counts behind it, and the timer `enable` arms. The timer holds no reference
// to the histogram, so it is the histogram that has to take it back, at
// `disable` and where the last holder lets go of one that is still sampling.
// That second one is the path that is easy to lose.
import { monitorEventLoopDelay } from "node:perf_hooks";

const TURNS = Number(process.argv[2] ?? "500");

let seen = 0;
for (let i = 0; i < TURNS; i++) {
  const h = monitorEventLoopDelay({ resolution: 1 });
  seen += h.enable() ? 1 : 0;
  // Switched off, switched off and on again, or dropped while still on.
  if (i % 3 === 0) {
    seen += h.disable() ? 1 : 0;
  } else if (i % 3 === 1) {
    h.disable();
    h.reset();
    seen += h.enable() ? 1 : 0;
  }

  // The readings that build something: a `Map` at each read and a `bigint`
  // for each of the whole ones.
  seen += h.percentiles.size;
  seen += h.countBigInt === 0n ? 1 : 0;
  seen += h.minBigInt > h.maxBigInt ? 1 : 0;
  seen += h.percentileBigInt(50) === 511n ? 1 : 0;

  // The failure paths, each of which throws with the histogram still held.
  try {
    h.percentile(0);
  } catch (e) {
    seen += (e as Error).message.length;
  }
  try {
    monitorEventLoopDelay({ resolution: 0 });
  } catch (e) {
    seen += (e as Error).message.length;
  }
}

// One held to the end and still sampling, so the number is a constant rather
// than zero, and the program ends anyway.
const kept = monitorEventLoopDelay();
console.log(seen > 0, kept.enable());
