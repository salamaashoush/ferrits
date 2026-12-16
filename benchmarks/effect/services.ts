import { Context, Effect, Layer } from "effect";

class Scale extends Context.Service<Scale, { readonly factor: number }>()("bench/Scale") {}
const layer = Layer.succeed(Scale, { factor: 7 });

const N = 1_000_000;
const program = Effect.gen(function*() {
  let acc = 0;
  for (let i = 0; i < N; i++) {
    const s = yield* Scale;
    acc += s.factor + (i & 15);
  }
  return acc;
}).pipe(Effect.provide(layer));

const t0 = performance.now();
const result = await Effect.runPromise(program);
const dt = performance.now() - t0;
console.log(JSON.stringify({ bench: "services", result, ms: Math.round(dt * 100) / 100 }));
