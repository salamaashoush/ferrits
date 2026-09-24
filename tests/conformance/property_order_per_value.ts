// One interface written in two orders is two orders node enumerates, one per
// value: `{ x, y }` lists `x` first and `{ y, x }` lists `y` first, through
// every reader. A value of such a layout carries which order it was made in,
// and a copy made from one, by spread or by rest, carries the order its
// source had less what it took out.

interface Point { x: number; y: string; z: boolean }
const first: Point = { x: 1, y: "a", z: true };
const second: Point = { z: false, y: "b", x: 2 };

for (const p of [first, second]) {
  console.log(p, Object.keys(p));
  console.log(JSON.stringify(p), JSON.stringify(p, (_k, v: unknown) => v), JSON.stringify(p, null, 1));
  const names: string[] = [];
  for (const k in p) names.push(k);
  console.log(names.join(","));
  const { x, ...rest } = p;
  console.log(x, rest, Object.keys(rest));
  console.log({ ...p }, { ...p, x: p.x + 10 }, structuredClone(p));
}

function make(flip: boolean): Point {
  return flip ? { y: "f", z: true, x: 9 } : { x: 8, y: "g", z: false };
}
console.log(make(true), make(false), [make(true), make(false)]);
console.log({ inner: second, list: [first, second] }, JSON.stringify({ inner: second, list: [first, second] }));

interface Sparse { k: string; o?: number; m: boolean }
const sparse: Sparse[] = [{ k: "1", m: true }, { m: false, o: 3, k: "2" }, { o: 4, k: "3", m: true }];
for (const s of sparse) console.log(s, Object.keys(s), JSON.stringify(s));
