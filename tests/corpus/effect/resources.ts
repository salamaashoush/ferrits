import { Effect, Exit } from "effect";
const events: string[] = [];
const successful = Effect.acquireUseRelease(
  Effect.sync(() => { events.push("open:success"); return 9; }),
  (value) => Effect.succeed(value + 1),
  (_, exit) => Effect.sync(() => { events.push(Exit.isSuccess(exit) ? "close:success" : "close:failure"); })
);
const failed = Effect.acquireUseRelease(
  Effect.sync(() => { events.push("open:failure"); return 0; }),
  () => Effect.fail("failed"),
  (_, exit) => Effect.sync(() => { events.push(Exit.isSuccess(exit) ? "close:success" : "close:failure"); })
).pipe(Effect.catch((error) => Effect.succeed(error)));
const program = Effect.gen(function*() {
  const value = yield* successful;
  const error = yield* failed;
  return { value, error, events };
});
console.log(JSON.stringify(await Effect.runPromise(program)));
