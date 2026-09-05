// A wasm exception, raised and caught every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/wasm_exceptions.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. An exception is a
// heap object carrying its tag's payload, and there is no `drop` for one in
// wasm: `catch` and `catch_all` give it back, `catch_all_ref` hands it to the
// frame, and a `throw_ref` passes it on. Every one of those is a place a
// reference can be lost, and the shape that exercises all of them at once is
// a cleanup that catches by reference, does something, and raises the same
// exception again for an outer handler.
//
// The trap turn is here for the other direction: a trap is not a wasm
// exception, so the pad it lands in has to let it past rather than take it,
// and the value it carries is an `Error` this program owns.
import * as m from "../wasm/exceptions/exceptions.wasm";

const N = Number(process.argv[2] ?? "500");

// Caught inside the module, by tag and by the fallback.
let coded = 0;
for (let i = 0; i < N; i++) {
  coded = (coded + m.byCode(1 + (i % 3))) % 251;
}
console.log(coded);

// The two-value payload, which allocates the wider array.
let paired = 0n;
for (let i = 0; i < N; i++) {
  paired = (paired + m.byPair(1 + (i % 3))) % 251n;
}
console.log(String(paired));

// Caught by reference and raised again, which is the pair that has no
// destructor and needs the frame to release what it took.
let unwound = 0;
for (let i = 0; i < N; i++) {
  unwound = (unwound + m.outer(1 + (i % 3))) % 251;
}
console.log(unwound);

// A trap through the same pads, which must let it past rather than take it,
// and an `Error` this program then catches and drops.
let trapped = 0;
for (let i = 0; i < N; i++) {
  try {
    trapped = (trapped + m.trapped()) % 251;
  } catch (e) {
    trapped = (trapped + (e as Error).name.length) % 251;
  }
}
console.log(trapped);
