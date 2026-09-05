// A wasm module's linear memory, which is the `ArrayBuffer` this runtime
// already has.
//
// Nothing here is a second mechanism. The bytes are a buffer, so a program
// reaches into them with the typed arrays that already exist, and `memory.grow`
// is a transfer: the buffer that was there detaches and every view over it
// reads `undefined` afterwards, which is what the specification says a grow
// does to a view and what node does too.
//
// bun-diverges: bun does not implement the WebAssembly ESM integration, so
// `import * as m from "./memory.wasm"` gives it a namespace with no exports.
import * as m from "./memory.wasm";

const n = (x: number): string => String(x);

// The data segments, written before the program's first statement.
const bytes = new Uint8Array(m.memory.buffer);
console.log(`data ${n(bytes[0] ?? -1)} ${n(bytes[5] ?? -1)} ${n(m.byteAt(64))}`);
console.log(`text ${new TextDecoder().decode(bytes.subarray(64, 79))}`);

m.poke(200, 0x01020304);
console.log(`poke ${n(m.peek(200))} ${n(m.byteAt(200))} ${n(m.shortAt(200))}`);

// The same bytes from either side: what wasm wrote, read through a view.
const view = new DataView(m.memory.buffer);
console.log(`view ${n(view.getInt32(200, true))} ${n(view.getUint8(203))}`);
view.setInt32(300, -123456, true);
console.log(`back ${n(m.peek(300))}`);

m.fill(400, 65, 8);
m.copy(500, 400, 8);
console.log(`bulk ${n(m.byteAt(400))} ${n(m.byteAt(407))} ${n(m.byteAt(500))} ${n(m.sum(400, 8))}`);

// A view over the whole memory, and what a grow does to it.
console.log(`pages ${n(m.pages())} ${n(bytes.byteLength)}`);
console.log(`grow ${n(m.grow(1))} ${n(m.pages())}`);
const gone = bytes[0];
console.log(`detached ${n(bytes.byteLength)} ${gone === undefined ? "undefined" : n(gone)}`);
const after = new Uint8Array(m.memory.buffer);
console.log(`fresh ${n(after.byteLength)} ${n(after[0] ?? -1)} ${n(after[65536] ?? -1)}`);
console.log(`limit ${n(m.grow(10))} ${n(m.pages())} ${n(m.grow(2))} ${n(m.pages())}`);
