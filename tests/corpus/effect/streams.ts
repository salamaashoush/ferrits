import { Effect, Stream } from "effect";
const stream = Stream.fromIterable([1, 2, 3, 4, 5, 6]).pipe(
  Stream.map((n) => n * 3),
  Stream.filter((n) => n % 2 === 0),
  Stream.take(2)
);
console.log(JSON.stringify(await Effect.runPromise(Stream.runCollect(stream))));
