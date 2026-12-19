import { Effect, Fiber, Ref, Stream, SubscriptionRef, SynchronizedRef } from "effect";

const program = Effect.gen(function*() {
  // 1. Ref operations
  const ref = yield* Ref.make(10);
  const prev = yield* Ref.getAndUpdate(ref, (n) => n + 5);
  const modOut = yield* Ref.modify(ref, (n) => [`was:${n}`, n * 2]);
  const refFinal = yield* Ref.get(ref);

  // 2. SynchronizedRef effectful atomic updates
  const syncRef = yield* SynchronizedRef.make<number[]>([1]);
  yield* Effect.all([2, 3, 4].map((n) =>
    SynchronizedRef.updateEffect(syncRef, (xs) =>
      Effect.yieldNow.pipe(Effect.as([...xs, n]))
    )
  ), { concurrency: "unbounded" });
  const syncSum = (yield* SynchronizedRef.get(syncRef)).reduce((a, b) => a + b, 0);
  const syncLen = (yield* SynchronizedRef.get(syncRef)).length;
  const syncMod = yield* SynchronizedRef.modifyEffect(syncRef, (xs) =>
    Effect.succeed([xs.length, [...xs, 5]])
  );
  const syncFinalSum = (yield* SynchronizedRef.get(syncRef)).reduce((a, b) => a + b, 0);

  // 3. SubscriptionRef live changes stream
  const subRef = yield* SubscriptionRef.make(0);
  const collector = yield* Effect.forkChild(
    SubscriptionRef.changes(subRef).pipe(Stream.take(4), Stream.runCollect)
  );
  yield* Effect.yieldNow;
  yield* SubscriptionRef.set(subRef, 1);
  yield* Effect.yieldNow;
  yield* SubscriptionRef.update(subRef, (n) => n + 9);
  yield* Effect.yieldNow;
  yield* SubscriptionRef.updateEffect(subRef, (n) => Effect.succeed(n * 2));
  const subChanges = Array.from(yield* Fiber.join(collector));

  return { prev, modOut, refFinal, syncSum, syncLen, syncMod, syncFinalSum, subChanges };
});

console.log(JSON.stringify(await Effect.runPromise(program)));
