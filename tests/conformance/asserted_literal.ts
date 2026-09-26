// `{ ... } as T` is checked by comparability rather than for excess
// properties, so a literal may write what `T` has not got. It is built at a
// layout of its own and read at `T`, and it prints, writes JSON and lists its
// keys with everything it was written with.

interface Meta {}
interface Point { x: number; y?: number }
const m = { rtp: 5 } as Meta;
const p = { x: 1, z: "extra" } as Point;
console.log(JSON.stringify(m), p.x, p.y, JSON.stringify(p), p);
function take(meta: Meta): string { return JSON.stringify(meta); }
console.log(take({ a: 1, b: "two" } as Meta));
const w = { rtp: 5 };
const m2: Meta = w;
console.log(JSON.stringify(m2), m2, JSON.stringify(w as Meta));
