import { Effect, Fiber } from "effect";

const N = 50_000;
const program = Effect.gen(function*() {
  const fibers: Array<Fiber.Fiber<number>> = [];
  for (let i = 1; i <= N; i++) {
    fibers.push(yield* Effect.forkChild(Effect.succeed(i).pipe(Effect.map((x) => x * 2 + 1))));
  }
  let sum = 0;
  for (let i = 0; i < fibers.length; i++) {
    sum += yield* Fiber.join(fibers[i]!);
  }
  return sum;
});
const t0 = performance.now();
const result = await Effect.runPromise(program);
const dt = performance.now() - t0;
console.log(JSON.stringify({ bench: "fibers", result, ms: Math.round(dt * 100) / 100 }));
