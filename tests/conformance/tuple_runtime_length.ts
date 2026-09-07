// Compare Node array inspection as well as logical length and stored values.
import { deepStrictEqual, notDeepStrictEqual } from "node:assert";
function show(label: string, values: [string?, string?]): void {
  const alias = values;
  const [, ...tail] = alias;
  console.log(label, values.length, tail.length, JSON.stringify(values), JSON.stringify(tail));
  console.log(values);
  console.log([...values]);
  let visits = 0;
  for (const value of values) { visits++; }
  console.log("visits", visits);
}
show("empty", []);
show("explicit", [undefined]);
show("one", ["first"]);
show("two", ["first", "second"]);
function rest(...values: [number?, number?]): void {
  console.log("rest", values.length, JSON.stringify(values));
}
rest();
rest(undefined);
rest(1, 2);
const adapted: (...values: [number?, number?]) => void = rest;
adapted(42);
const empty: [number?] = [];
const explicit: [number?] = [undefined];
const fixedEmpty: [] = [];
notDeepStrictEqual(empty, explicit);
deepStrictEqual(empty, fixedEmpty);
deepStrictEqual(explicit, [undefined] as [number?]);
console.log("equality", empty.length, explicit.length);
const grown: [number?, number?] = [];
const grownAlias = grown;
grownAlias[0] = undefined;
console.log("grow", grown.length, JSON.stringify(grown));
grownAlias[1] = 42;
console.log("grow", grown.length, JSON.stringify(grown));
let total = 0;
for (let i = 0; i < 1000; i++) {
  const current: [string?] = i % 2 === 0 ? [] : [String(i)];
  const [...copy] = current;
  total += current.length + copy.length;
}
console.log("allocated", total);
