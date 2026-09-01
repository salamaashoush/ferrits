// A union of object members, narrowed by `instanceof` and read out again.
//
//   ./target/release/tsllvm build --stats examples/leaks/instanceof_builtins.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// The test reads the tag off the value and answers a boolean, so the value it
// asked about has to be released whatever the answer was. What the narrowing
// then does is read the member back out, which is a second reference on the
// same block; a branch that takes one and does not give it back leaks nothing
// `--rc-check` can see, because a reference never released is not a count that
// went wrong.
//
// Both shapes are here: the sum, whose members are the tags, and the `unknown`,
// whose object member is a described box holding the value and its type.
const TURNS = Number(process.argv[2] ?? "500");

function measure(x: string | ArrayBuffer | Blob): number {
  if (x instanceof ArrayBuffer) {
    return x.byteLength;
  }
  if (x instanceof Blob) {
    return x.size;
  }
  return x.length;
}

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  const n = String(i);

  sink += measure("text-" + n);
  sink += measure(new ArrayBuffer(8));
  sink += measure(new Blob(["part-" + n, "second"]));

  // The value held in a name across the test, so the narrowed read is a
  // second reference rather than the only one.
  const held: string | ArrayBuffer | Blob = i % 2 === 0
    ? new Blob([n])
    : new ArrayBuffer(4);
  if (held instanceof Blob) {
    sink += held.size + held.type.length;
  } else if (held instanceof ArrayBuffer) {
    sink += new Uint8Array(held).length;
  }

  // The branch that answers false, and the one no member can answer at all.
  sink += held instanceof URL ? 1 : 0;

  // A described box, which is the other side of the same test. Two
  // statements rather than a conditional: a union of the two is a sum, and
  // widening one of those into an `unknown` is refused by name.
  let boxed: unknown = new URL("https://example.com/" + n);
  if (i % 3 === 0) {
    boxed = new Blob([n, "x"]);
  }
  if (boxed instanceof Blob) {
    sink += boxed.size;
  } else if (boxed instanceof URL) {
    sink += boxed.pathname.length;
  }
  sink += boxed instanceof ArrayBuffer ? 1 : 0;
}
console.log("turns:", TURNS, "sink:", sink);
export {};
