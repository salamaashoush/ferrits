import { Effect } from "effect";
const value = Effect.runSync(Effect.succeed(3).pipe(
  Effect.map((n) => n * 4),
  Effect.flatMap((n) => Effect.succeed(n + 2))
));
console.log(value);
