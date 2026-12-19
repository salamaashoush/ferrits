import { Effect, Sink, Stream } from "effect";

const program = Effect.gen(function*() {
  // 1. zip + scan + map + filter + Sink.sum
  const s1 = Stream.fromIterable([1, 2, 3, 4, 5]);
  const s2 = Stream.fromIterable([10, 20, 30, 40, 50]);
  const zipped = Stream.zip(s1, s2).pipe(
    Stream.map(([a, b]) => a + b),
    Stream.scan(() => 0, (acc, x) => acc + x)
  );
  const zippedOut = Array.from(yield* Stream.runCollect(zipped));

  // 2. flatMap with concurrency + Sink.fold
  const flat = Stream.fromIterable([1, 2, 3, 4]).pipe(
    Stream.flatMap((n) => Stream.fromIterable([n, n * 10]), { concurrency: 2 })
  );
  const flatSum = yield* Stream.run(flat, Sink.fold(() => 0, () => true, (acc, x) => Effect.succeed(acc + x)));

  // 3. Error recovery in streams + scoped ensuring finalizer
  const finalizers: string[] = [];
  const recovered = Stream.concat(
    Stream.fromIterable([1, 2]),
    Stream.fail("stream-err")
  ).pipe(
    Stream.ensuring(Effect.sync(() => { finalizers.push("inner:done"); })),
    Stream.catch((e) => Stream.make(e.length, 99))
  );
  const recoveredOut = Array.from(yield* Stream.runCollect(recovered));

  // 4. grouped + take
  const grouped = Stream.fromIterable([1, 2, 3, 4, 5, 6, 7]).pipe(
    Stream.grouped(3),
    Stream.map((chunk) => Array.from(chunk))
  );
  const groupedOut = Array.from(yield* Stream.runCollect(grouped));

  // 5. merge two streams and collect sorted
  const merged = Stream.merge(
    Stream.fromIterable([1, 3, 5]),
    Stream.fromIterable([2, 4, 6])
  );
  const mergedSorted = Array.from(yield* Stream.runCollect(merged)).sort((a, b) => a - b);

  return { zippedOut, flatSum, recoveredOut, finalizers, groupedOut, mergedSorted };
});

console.log(JSON.stringify(await Effect.runPromise(program)));
