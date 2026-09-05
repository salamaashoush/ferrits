// A wasm module's memory, taken and let go every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/wasm_memory.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. What this catches
// is the chain a wasm memory adds to the one `array_buffer.ts` already covers:
// the module holds a `WebAssembly.Memory`, `m.memory` hands out a counted
// reference to it, `.buffer` hands out a counted reference to the bytes under
// it, and a view over those holds the buffer. Four links, and dropping any one
// of them wrongly is either a leak that grows with the turn count or a read of
// bytes that were freed.
//
// The module itself is never released: it is a program-lifetime object like a
// module-level `const`, so its own allocation is the same at both sizes and
// what is being watched is everything the turns add on top of it.
import * as m from "../wasm/memory/memory.wasm";

const N = Number(process.argv[2] ?? "500");

// The memory object, taken and dropped without its bytes ever being reached.
let seen = 0;
for (let i = 0; i < N; i++) {
  const mem = m.memory;
  seen = (seen + (mem.buffer.byteLength > 0 ? 1 : 0)) % 251;
}
console.log(seen);

// The buffer, and views over it that outlive the expression that made them.
let sum = 0;
for (let i = 0; i < N; i++) {
  const bytes = new Uint8Array(m.memory.buffer, 0, 32);
  bytes[0] = i % 251;
  const words = new Uint32Array(m.memory.buffer, 0, 8);
  const view = new DataView(m.memory.buffer, 0, 32);
  sum = (sum + (bytes[0] ?? 0) + (words[0] ?? 0) + view.getUint8(0)) % 251;
}
console.log(sum);

// Several views alive at once, released in an order that is not the one they
// were made in, which is what the buffer's view list has to survive.
let many = 0;
for (let i = 0; i < N; i++) {
  const a = new Uint8Array(m.memory.buffer, 0, 16);
  const b = new Uint16Array(m.memory.buffer, 0, 8);
  const c = new Float64Array(m.memory.buffer, 0, 2);
  a[1] = 7;
  many = (many + a.length + b.length + c.length) % 251;
}
console.log(many);

// What the module writes and the program reads, so the bytes are live on both
// sides of every turn rather than only allocated.
let crossed = 0;
for (let i = 0; i < N; i++) {
  m.poke(64, i);
  const view = new DataView(m.memory.buffer);
  crossed = (crossed + (view.getInt32(64, true) % 251) + (m.peek(64) % 251)) % 251;
}
console.log(crossed);
