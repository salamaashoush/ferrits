// A wasm exception is an exception, and it goes through the unwinder a
// TypeScript `throw` already uses.
//
// `throw` allocates the tag's payload and raises; `try_table` is a landing pad
// and a switch on the tag, so a clause the module did not write lets the
// exception past rather than swallowing it. That is what keeps a trap
// uncatchable: `unreachable` is not an exception, and `catch_all` does not
// take one.
//
// `catch_all_ref` and `throw_ref` are what a destructor on the unwind path
// compiles to, and they are the pair that needs an owner: wasm has no way to
// release an `exnref`, so the frame that caught one holds it and drops it on
// the way out unless a `throw_ref` took it back.
//
// bun-diverges: bun does not implement the WebAssembly ESM integration, so
// `import * as m from "./exceptions.wasm"` gives it a namespace with no
// exports on it.
import * as m from "./exceptions.wasm";

const n = (x: number): string => String(x);

// 0 raises nothing, 1 a code, 2 a code and a size, 3 a bare tag, 4 a trap.
for (let k = 0; k < 4; k++) {
  console.log(`byCode(${n(k)}) ${n(m.anything(k))} ${n(m.byCode(k))}`);
}
for (let k = 0; k < 4; k++) {
  console.log(`byPair(${n(k)}) ${String(m.byPair(k))}`);
}
for (let k = 0; k < 4; k++) {
  console.log(`outer(${n(k)}) ${n(m.outer(k))}`);
}
// Every `outer` above went through `cleanup`, which raises what it caught
// again after counting itself.
console.log(`cleanups ${n(m.unwound())}`);

// A trap leaves the module rather than being caught by `catch_all`, and it
// arrives here as the `RuntimeError` the specification names.
try {
  console.log(`trapped ${n(m.trapped())}`);
} catch (e) {
  const err = e as Error;
  console.log(`trapped ${err.name}: ${err.message}`);
}

// And the module still works afterwards.
console.log(`still here ${n(m.anything(0))} ${n(m.byCode(1))}`);
