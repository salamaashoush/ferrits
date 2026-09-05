// A promise per timer, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/timers_promises.ts -o /tmp/t
//   /tmp/t 300 && /tmp/t 600
//
// `live=` on the last line has to be the same at both sizes. Every one of
// these is a `new Promise` whose executor captured a value, a closure the
// timer holds until it fires, and a timer the loop holds until then: three
// references per turn and each let go somewhere else. The generator half adds
// a suspended frame per step, which is the one that would grow without being
// visible in any single turn's output.
import { scheduler, setInterval, setTimeout } from "node:timers/promises";

const N = Number(process.argv[2] ?? "300");

let seen = 0;
for (let i = 0; i < N; i++) {
  // The value form, which carries a counted string through the promise.
  const carried = await setTimeout(1, `turn ${i}`);
  seen = (seen + carried.length) % 251;
  // And the empty one, whose `void` is the default type argument.
  await setTimeout(1);
  await scheduler.wait(1);
}

// The generator, stepped and abandoned every turn: the loop breaks, so what
// has to go back is a suspended frame rather than one that ran to its end.
for (let i = 0; i < N; i++) {
  for await (const tick of setInterval(1, `tick ${i}`)) {
    seen = (seen + tick.length) % 251;
    break;
  }
}
console.log(seen);
