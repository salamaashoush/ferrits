// `[...m]` on a `Map`, whose elements are entries rather than values.
//
// The spread lowering asked the runtime for `ts_map_values` here, which
// answers one dense array of the values, while the element type the checker
// gave the literal is the `[K, V]` pair. Nothing rejected that: the IR
// verified, and every later read of an element loaded a `number` and used it
// as a pointer, so a program doing what the one below does took a bus error.
// `[...m.entries()]` went through the tuple layout and was correct all along,
// which is what made the two spellings disagree.
//
// Both spellings are here, on both key representations, through each path a
// spread reaches: a literal, a literal with more after it, a call argument,
// a constructor and a `for...of`.
const prices = new Map<string, number>([["apple", 3], ["pear", 5], ["plum", 7]]);
const codes = new Map<number, string>([[1, "a"], [2, "b"]]);

console.log("entries:", [...prices]);
console.log("same:", [...prices.entries()]);
console.log("numeric keys:", [...codes]);

const withMore: [string, number][] = [...prices, ["fig", 11]];
console.log("appended:", withMore.length, withMore[3]);

function total(xs: [string, number][]): number {
  let n = 0;
  for (const [, v] of xs) n += v;
  return n;
}
console.log("through a call:", total([...prices]));

const copy = new Map<string, number>([...prices]);
console.log("round trip:", copy.size, copy.get("pear"));

for (const [k, v] of [...prices]) console.log("walk:", k, v);

// The sort a word count does, which is where this was found: the pairs are
// compared by their second slot, so a value read as a pointer never returns.
const top = [...prices].sort((a, b) => b[1] - a[1]).slice(0, 2);
console.log("sorted:", top);

// A Set spreads to its elements, not to pairs, and shares the branch.
console.log("set:", [...new Set(["c", "a", "c"])]);
