import { Effect, Fiber } from "effect";
const program = Effect.gen(function*() {
  const child = yield* Effect.forkChild(Effect.succeed(11));
  const values = yield* Effect.all([1, 2, 3, 4].map((n) =>
    Effect.sleep("1 millis").pipe(Effect.as(n * n))
  ), { concurrency: 2 });
  const result = yield* Fiber.join(child);
  return { values, result };
});
console.log(JSON.stringify(await Effect.runPromise(program)));
