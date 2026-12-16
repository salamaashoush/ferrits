import { Schema } from "effect";

const Person = Schema.Struct({
  name: Schema.String,
  age: Schema.FiniteFromString,
  scores: Schema.Array(Schema.Number)
});
const decode = Schema.decodeUnknownSync(Person);
const inputs = [
  { name: "Ada", age: "37", scores: [3, 5, 8] },
  { name: "Grace", age: "85", scores: [10, 20, 30] },
  { name: "Alan", age: "41", scores: [1, 1, 2, 3, 5] },
  { name: "Edsger", age: "72", scores: [7, 11] }
];
const N = 200_000;
const t0 = performance.now();
let total = 0;
for (let i = 0; i < N; i++) {
  const p = decode(inputs[i & 3]!);
  total += p.age + p.scores.length;
}
const dt = performance.now() - t0;
console.log(JSON.stringify({ bench: "schema", result: total, ms: Math.round(dt * 100) / 100 }));
