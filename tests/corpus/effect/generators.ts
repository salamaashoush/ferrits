import { Effect } from "effect";
const program = Effect.gen(function*() {
  let total = 0;
  for (let i = 1; i <= 100; i++) {
    total += yield* Effect.succeed(i);
  }
  const doubled = yield* Effect.sync(() => total * 2);
  return doubled + (yield* Effect.succeed(1));
});
console.log(Effect.runSync(program));
