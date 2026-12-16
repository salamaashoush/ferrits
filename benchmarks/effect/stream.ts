import { Effect, Stream } from "effect";

const N = 1_000_000;
const t0 = performance.now();
const result = await Effect.runPromise(
  Stream.range(1, N).pipe(
    Stream.map((n) => n * 3),
    Stream.filter((n) => n % 2 === 0),
    Stream.runFold(() => 0, (acc, n) => acc + n)
  )
);
const dt = performance.now() - t0;
console.log(JSON.stringify({ bench: "stream", result, ms: Math.round(dt * 100) / 100 }));
