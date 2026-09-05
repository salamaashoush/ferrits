// `m[k] += 1` on a record, which is a read and a write rather than a place:
// the key decides where the value goes and the table may have to grow, so
// there is no address to hold across the arithmetic. It was refused by name,
// which made the counting loop below something a program could not write.
//
// The object and the key are evaluated once, which is what JavaScript promises
// and what `m[f()] += 1` can see.
const m: Record<string, number> = { a: 1, b: 10 };
m["a"]! += 2;
m["b"]! -= 3;
m["b"]! *= 4;
m["b"]! **= 2;
m["b"]! |= 3;
m["b"]! <<= 1;
console.log(m["a"], m["b"]);

// A key the table has not got reads as `undefined`, and node's answer for it
// is NaN rather than leaving the value alone.
m["missing"]! += 1;
console.log(m["missing"]);

let calls = 0;
function once(): string {
  calls++;
  return "a";
}
m[once()]! += 100;
console.log(m["a"], calls);

const words: Record<string, string> = { x: "a" };
words["x"]! += "bc";
console.log(words["x"]);

const wide: Record<string, bigint> = { n: 5n };
wide["n"]! += 7n;
console.log(wide["n"]);

// The shape this is for, written the way it reads rather than with the
// `?? 0` that used to be the only form that compiled.
const tally: Record<string, number> = {};
for (const w of ["a", "b", "a", "c", "a"]) {
  tally[w] = (tally[w] ?? 0) + 1;
}
console.log(JSON.stringify(tally));
export {};
