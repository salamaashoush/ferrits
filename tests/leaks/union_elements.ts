// What a discriminated union still holds once it is out of scope.
//
//   ./target/release/tsllvm --stats examples/leaks/union_elements.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes.
//
// A union is released by a function that reads the tag out of the object's
// `kind` word and calls that member's release. Two things had to be true for
// that to happen at all, and neither was:
//
//   - `rc.rs` has to count a union at all. It knew about `Ty::Shape` and not
//     about `Ty::Union`, so a union local was assigned without taking a
//     reference and released anyway, which is a use-after-free rather than a
//     leak: the read after it returned whatever the allocator had reused the
//     block for.
//   - A union inside a container needs element operations. They were null, so
//     an array of unions released nothing it held, and every element of every
//     array leaked. That is this file: the arrays go out of scope each turn,
//     and the strings inside the members are what makes it visible.
//
// The members here hold strings rather than numbers on purpose. A member whose
// fields are all numbers leaks only its own block, which is small enough to
// hide; a string inside it is another allocation that goes with it.

type Event =
  | { kind: "message"; text: string; from: string }
  | { kind: "error"; reason: string }
  | { kind: "tick"; at: number };

function describe(e: Event): string {
  if (e.kind === "message") {
    return e.from + ": " + e.text;
  } else if (e.kind === "error") {
    return "error " + e.reason;
  } else {
    return "tick " + e.at;
  }
}

const turns = Number(process.argv[2] ?? "20000");
let acc = 0;
for (let i = 0; i < turns; i++) {
  // An array of unions, which is what needed the element operations.
  const batch: Event[] = [
    { kind: "message", text: "body " + i, from: "sender " + i },
    { kind: "error", reason: "failed " + i },
    { kind: "tick", at: i },
  ];
  for (const e of batch) {
    acc = acc + describe(e).length + e.kind.length;
  }

  // A union held on its own, assigned through a local, which is the shape that
  // was releasing a value it had never taken a reference to.
  const one: Event = i % 2 === 0
    ? { kind: "message", text: "solo " + i, from: "me" }
    : { kind: "error", reason: "solo " + i };
  const alias = one;
  acc = acc + describe(alias).length;
}
console.log("acc:", acc);
export {};
