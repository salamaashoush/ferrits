// bun-diverges: JavaScriptCore writes its own messages for a bad `take` or
// `drop` count. Node says `-1 must be positive`, where bun says
// `Iterator.prototype.take argument must be non-negative safe integer or
// +Infinity`; the name is `RangeError` in both and node is the reference the
// contract names.
// Iterators are not arrays: `for...of`, spread and `Array.from` work on them,
// and so do the ES2025 helpers, but the array methods do not (calling one is a
// TypeError in JavaScript and a type error here).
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

// ---------------------------------------------------------- the ES2025 helpers

// Lazy by specification, which here means one loop over the snapshot rather
// than one per link. Everything below is what a program can see of that.
const nums = new Map<string, number>([["a", 1], ["b", 2], ["c", 3], ["d", 4]]);
console.log(nums.values().map((v) => v * 2).toArray().join(","));
console.log(nums.values().filter((v) => v % 2 === 0).toArray().join(","));
console.log(nums.values().take(2).toArray().join(","), nums.values().drop(2).toArray().join(","));
console.log(nums.keys().map((k) => k.toUpperCase()).take(2).toArray().join(","));
console.log(nums.values().reduce((a, v) => a + v, 0));
console.log(nums.values().some((v) => v > 3), nums.values().every((v) => v > 0));
console.log(nums.values().find((v) => v > 2));
console.log(nums.values().flatMap((v) => [v, -v]).toArray().join(","));
console.log([...nums.values().map((v) => v + 1)].join(","));
nums.values().forEach((v, i) => console.log("each", i, v));

// `take` stops the callbacks in front of it, and a `filter` that rejects keeps
// the `map` after it from running. Both are what laziness means, and both are
// only true because the chain is one loop.
console.log(
  nums.values().map((v) => { console.log("mapped", v); return v * 2; }).take(2)
    .toArray().join(","),
);
console.log(
  nums.values()
    .filter((v) => v % 2 === 0)
    .map((v) => { console.log("kept", v); return v; })
    .toArray().join(","),
);

// The count is read the way the specification reads it: a fraction truncates,
// an infinity is the whole remainder, and a NaN or a negative is a RangeError
// before the walk starts.
console.log(nums.values().take(1.7).toArray().join(","));
console.log(nums.values().drop(1.7).toArray().join(","));
console.log(nums.values().take(Infinity).toArray().length);
try {
  nums.values().take(-1).toArray();
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
try {
  nums.values().drop(NaN).toArray();
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}

// An array's own iterator reaches the same surface, its elements being the
// payload the program already holds rather than a snapshot.
console.log([5, 6, 7].values().map((v) => v * 3).toArray().join(","));
console.log([5, 6, 7].entries().map(([i, v]) => `${i}:${v}`).toArray().join(","));

// Where a chain leaves the iterator it walked. `take` consumes what it took
// and no more, so the source still has the rest: this used to drain it, the
// snapshot the chain walks having moved the cursor to the end before the loop
// decided how much of it to read.
const four = [1, 2, 3, 4].values();
console.log("took   ", four.take(2).toArray().join(","));
console.log("left   ", four.toArray().join(","));

const five = [1, 2, 3, 4, 5].values();
console.log("odd    ", five.filter((x) => x % 2 === 1).take(2).toArray().join(","));
console.log("after  ", five.toArray().join(","));

const six = ["a", "b", "c"].values();
console.log("dropped", six.drop(1).toArray().join(","));
console.log("empty  ", `[${six.toArray().join(",")}]`);
