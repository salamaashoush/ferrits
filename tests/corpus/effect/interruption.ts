import { Deferred, Effect, Fiber } from "effect";
const events: string[] = [];
const program = Effect.gen(function*() {
  const ready = yield* Deferred.make<void>();
  const work = Effect.acquireUseRelease(
    Effect.sync(() => { events.push("acquired"); return 1; }),
    () => Deferred.succeed(ready, undefined).pipe(Effect.andThen(Effect.never)),
    () => Effect.sync(() => { events.push("released"); })
  );
  const child = yield* Effect.forkChild(work);
  yield* Deferred.await(ready);
  yield* Fiber.interrupt(child);
  return events;
});
console.log(JSON.stringify(await Effect.runPromise(program)));
