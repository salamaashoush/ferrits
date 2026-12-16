import { Effect } from "effect";

const N = 1_000_000;
const program = Effect.gen(function*() {
  let total = 0;
  for (let i = 1; i <= N; i++) {
    total += yield* Effect.succeed(i);
  }
  return total;
});
const t0 = performance.now();
const result = Effect.runSync(program);
const dt = performance.now() - t0;
console.log(JSON.stringify({ bench: "gen_loop", result, ms: Math.round(dt * 100) / 100 }));
