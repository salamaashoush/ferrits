// What a union with no layout in common, a record, and a compiled pattern still
// hold once they are out of scope.
//
//   ./target/release/tsllvm --stats examples/leaks/sums_and_patterns.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes.
//
// Three things were wrong here at once, and each cost every iteration:
//
// A record of unions had null element operations, because the list of types
// whose release the emitter writes named the discriminated kind and not this
// one. So the table released nothing it held: sixty-seven megabytes over two
// hundred thousand parses.
//
// A replacement built its result through `realloc` and handed the bytes to a
// string, whose release gives them back to the bump allocator. Two heaps
// disagreeing about one block, which showed as an allocation count that went
// negative.
//
// And the buffer grew in powers of two while a flat string's release gives back
// exactly its length and a terminator, so every replacement lost the difference.

type Value = string | number | boolean | string[];

function widen(i: number): Value {
  const k = i % 4;
  if (k === 0) {
    return "text " + i;
  }
  if (k === 1) {
    return i;
  }
  if (k === 2) {
    return i % 2 === 0;
  }
  return ["a" + i, "b" + i];
}

function describe(v: Value): number {
  if (typeof v === "string") {
    return v.length;
  }
  if (typeof v === "number") {
    return 1;
  }
  if (typeof v === "boolean") {
    return 2;
  }
  return v.length;
}

const turns = Number(process.argv[2] ?? "20000");
let acc = 0;
for (let i = 0; i < turns; i++) {
  // A record whose values are unions, which is what had no element operations.
  const bag: Record<string, Value> = {};
  bag["a"] = widen(i);
  bag["b"] = widen(i + 1);
  bag["c"] = widen(i + 2);
  for (const key of Object.keys(bag)) {
    acc = acc + describe(bag[key]!);
  }

  // A union held on its own and passed through a local.
  const one = widen(i + 3);
  const alias = one;
  acc = acc + describe(alias);

  // A replacement, whose result is a string built a piece at a time.
  acc = acc + ("some-name-" + i).replaceAll(/-([a-z])/g, (_, c: string) => c.toUpperCase()).length;
  acc = acc + ("x/y/z " + i).replaceAll(/[^a-zA-Z0-9_]/g, "_").length;
  acc = acc + ("a  b\t" + i).split(/\s+/).length;
}
console.log("acc:", acc);
export {};
