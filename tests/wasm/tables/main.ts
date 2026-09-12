// A table is the module's own storage until it grows past what it was
// declared with, and then the heap: `tables.wasm` declares two entries and
// no maximum, grows by a million, and calls through the far end. The rest
// is every table instruction over one table: `table.init` from a passive
// segment holding a null, `elem.drop` making a later `table.init` a trap,
// `table.copy` over ranges that overlap in both directions, which has to
// read every entry before it is written, `table.fill`, `table.get` and
// `table.set` moving an entry, and `call_indirect` through a null entry,
// which is the same trap as a signature mismatch. `wide.wasm` is a 64-bit
// table, whose indices and sizes are a `bigint` at the boundary.
//
// The `.wat` files beside the bytes are the source, assembled with
// `wasm-tools parse`.
//
// bun-diverges: bun has no WebAssembly ESM integration at all.
import * as m from "./tables.wasm";
import * as w from "./wide.wasm";

function caught(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "did not trap");
  } catch (e) {
    console.log(label, (e as Error).message);
  }
}

console.log(m.size(), m.call(0), m.call(1));
console.log(m.grow(3), m.size(), m.call(4));
m.init(3, 0, 2);
console.log(m.call(3), m.isNull(4));
caught("null entry", () => m.call(4));
m.init(2, 2, 1);
console.log(m.call(2));
m.copy(0, 2, 2);
console.log(m.call(0), m.call(1));
m.copy(1, 0, 3);
console.log(m.call(1), m.call(2), m.call(3));
m.copy(0, 1, 3);
console.log(m.call(0), m.call(1), m.call(2));
m.fill(3, 2);
console.log(m.call(3), m.call(4));
caught("fill past the end", () => m.fill(4, 2));
caught("copy past the end", () => m.copy(3, 0, 3));
m.drop();
caught("init after drop", () => m.init(0, 0, 1));
m.init(0, 0, 0);
console.log(m.growNull(1000000), m.size(), m.isNull(1000000));
caught("null at the far end", () => m.call(1000004));
m.set(1000004, 0);
console.log(m.call(1000004));
console.log(m.grow(1000000), m.size(), m.call(2000000));

console.log(w.size(), w.grow(3n), w.size(), w.call(2n));
caught("wide out of bounds", () => w.call(4n));
console.log(w.grow(4294967296n), w.size());
