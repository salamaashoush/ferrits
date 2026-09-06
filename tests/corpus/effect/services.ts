import { Context, Effect, Layer } from "effect";
class Scale extends Context.Service<Scale, { readonly factor: number }>()("validation/Scale") {}
const layer = Layer.succeed(Scale, { factor: 6 });
const program = Effect.gen(function*() {
  const scale = yield* Scale;
  return scale.factor * 7;
}).pipe(Effect.provide(layer));
console.log(await Effect.runPromise(program));
