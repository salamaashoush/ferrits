import { Effect } from "effect";
const failed = Effect.fail({ _tag: "Missing" as const, id: 7 });
const recovered = failed.pipe(Effect.catchTag("Missing", (error) => Effect.succeed(error.id + 10)));
console.log(Effect.runSync(recovered));
console.log(Effect.runSync(Effect.fail("bad").pipe(
  Effect.mapError((error) => error.toUpperCase()),
  Effect.match({ onFailure: (error) => "failure:" + error, onSuccess: () => "unexpected" })
)));
