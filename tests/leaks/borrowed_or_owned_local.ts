// A local that holds the argument it was handed on one path and a value of
// its own on another, then copied into a call argument, at two sizes.
//
//   ./target/release/ferrits build --stats tests/leaks/borrowed_or_owned_local.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes. The local takes no count on the
// borrowed path and a drop flag says so, so a flag set on the wrong path
// leaks the owned value or frees the caller's; the copy for the argument
// borrows from the local and keeps it alive across the call.
// turns: 500 1000
type Chunk = Uint8Array | string;

function size(c: Chunk): number {
  return typeof c === "string" ? c.length : c.byteLength;
}

function normalise(chunk: Chunk | undefined, widen: boolean): number {
  let value: Chunk | undefined;
  if (typeof chunk === "string") {
    value = widen ? new TextEncoder().encode(chunk) : chunk;
  } else if (chunk instanceof Uint8Array) {
    value = chunk;
  } else {
    value = "absent";
  }
  if (!value) return 0;
  return size(value);
}

const turns = Number(process.argv[2] ?? "500");
const bytes = new Uint8Array(32);
let total = 0;
for (let i = 0; i < turns; i++) {
  total += normalise(bytes, false);
  total += normalise("text " + i, i % 2 === 0);
  total += normalise("text " + i, false);
  total += normalise(undefined, true);
}
console.log("total:", total > 0);
