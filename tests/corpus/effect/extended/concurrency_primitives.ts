import { Deferred, Effect, Fiber, FiberMap, FiberSet, Latch, PubSub, Queue, Semaphore } from "effect";

const program = Effect.gen(function*() {
  // 1. Bounded Queue producer/consumer
  const q = yield* Queue.bounded<number>(2);
  const producer = yield* Effect.forkChild(Effect.gen(function*() {
    for (let i = 1; i <= 5; i++) {
      yield* Queue.offer(q, i * 10);
    }
    yield* Queue.end(q);
  }));
  const qItems: number[] = [];
  while (true) {
    const next = yield* Queue.take(q).pipe(Effect.option);
    if (next._tag === "None") break;
    qItems.push(next.value);
  }
  yield* Fiber.join(producer);

  // 2. PubSub broadcast to 2 subscribers
  const pubsub = yield* PubSub.bounded<string>(8);
  const subResult = yield* Effect.scoped(Effect.gen(function*() {
    const s1 = yield* PubSub.subscribe(pubsub);
    const s2 = yield* PubSub.subscribe(pubsub);
    yield* PubSub.publish(pubsub, "alpha");
    yield* PubSub.publish(pubsub, "beta");
    const a1 = yield* PubSub.take(s1);
    const a2 = yield* PubSub.take(s1);
    const b1 = yield* PubSub.take(s2);
    const b2 = yield* PubSub.take(s2);
    return { s1: [a1, a2], s2: [b1, b2] };
  }));

  // 3. Semaphore mutual exclusion & max concurrency = 1
  const sem = yield* Semaphore.make(1);
  let active = 0;
  let maxActive = 0;
  const semOut = yield* Effect.all([1, 2, 3, 4].map((n) =>
    sem.withPermits(1)(Effect.gen(function*() {
      active++;
      if (active > maxActive) maxActive = active;
      yield* Effect.yieldNow;
      const v = n * n;
      active--;
      return v;
    }))
  ), { concurrency: "unbounded" });

  // 4. Latch + Deferred
  const latch = yield* Latch.make(false);
  const gateLog: string[] = [];
  const waiter = yield* Effect.forkChild(Effect.gen(function*() {
    yield* latch.await;
    gateLog.push("passed");
    return 99;
  }));
  const def = yield* Deferred.make<number, string>();
  yield* Deferred.fail(def, "boom");
  const defErr = yield* Deferred.await(def).pipe(Effect.flip);
  yield* latch.open;
  const waiterVal = yield* Fiber.join(waiter);

  // 5. FiberSet & FiberMap scoped cleanup/interruption
  const cleanupLog: string[] = [];
  const fiberSum = yield* Effect.scoped(Effect.gen(function*() {
    const set = yield* FiberSet.make<number>();
    const map = yield* FiberMap.make<string, number>();
    let acc = 0;
    for (const n of [2, 4, 6]) {
      yield* FiberSet.run(set)(Effect.sync(() => { acc += n; return n; }));
    }
    yield* FiberMap.run(map, "bg")(
      Effect.never.pipe(Effect.onInterrupt(() => Effect.sync(() => { cleanupLog.push("map:interrupted"); })))
    );
    yield* Effect.yieldNow;
    yield* FiberSet.awaitEmpty(set);
    const hasBg = yield* FiberMap.has(map, "bg");
    return { acc, hasBg };
  }));

  return { qItems, subResult, semOut, maxActive, gateLog, defErr, waiterVal, fiberSum, cleanupLog };
});

console.log(JSON.stringify(await Effect.runPromise(program)));
