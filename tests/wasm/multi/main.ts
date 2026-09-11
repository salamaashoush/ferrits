// An export answering more than one value answers the array node's ESM
// integration builds, which here is the tuple its type section spells:
// a `number` for each `i32`, `f32` and `f64` and a `bigint` for an `i64`,
// in result order.
//
// `multi.wat` beside the bytes is the source, assembled with
// `wasm-tools parse`.
//
// bun-diverges: bun has no WebAssembly ESM integration at all.
import * as m from "./multi.wasm";

const [a, b] = m.pair(3);
console.log(a, b);
console.log(m.three());
const [x, y] = m.swap(1.5, 2.5);
console.log(x, y);
console.log(m.pair(-1).length, m.swap(0, 1));
