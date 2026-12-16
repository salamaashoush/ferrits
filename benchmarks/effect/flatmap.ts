import { Effect } from "effect";

const N = 200_000;
const t0 = performance.now();
let acc = 0;
for (let i = 0; i < N; i++) {
  acc += Effect.runSync(
    Effect.succeed(i).pipe(
      Effect.map((n) => n * 3 + 1),
      Effect.flatMap((n) => Effect.succeed(n - (n >> 2)))
    )
  );
}
const dt = performance.now() - t0;
console.log(JSON.stringify({ bench: "flatmap", result: acc, ms: Math.round(dt * 100) / 100 }));
