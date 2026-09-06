import { Effect, Schema } from "effect";
const Person = Schema.Struct({
  name: Schema.String,
  age: Schema.FiniteFromString,
  scores: Schema.Array(Schema.Number)
});
const decoded = Schema.decodeUnknownSync(Person)({ name: "Ada", age: "37", scores: [3, 5, 8] });
console.log(JSON.stringify(decoded));
const invalid = Schema.decodeUnknownEffect(Person)({ name: "Ada", age: "not-a-number", scores: [] }).pipe(
  Effect.match({ onFailure: () => "rejected", onSuccess: () => "unexpected" })
);
console.log(await Effect.runPromise(invalid));
