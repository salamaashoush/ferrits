// Iterators are not arrays: `for...of`, spread and `Array.from` work on them,
// array methods do not (calling one is a TypeError in JavaScript and a type
// error here).
const m = new Map<string, number>();
m.set("a", 1);
m.set("b", 2);
m.set("c", 3);

console.log(Array.from(m.keys()).join("|"));
console.log([...m.values()].reduce((a, b) => a + b, 0));

for (const k of m.keys()) { console.log("key", k); }

const it = m.values();
console.log(it.next().value, it.next().value, it.next().value, it.next().done);

const s = new Set<number>();
s.add(3); s.add(1); s.add(3);
console.log([...s].sort((a, b) => a - b).join(","), s.size);

// A consumed iterator stays consumed.
const once = m.keys();
console.log([...once].length, [...once].length);
