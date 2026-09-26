// A value of another layout or a class goes into an interface as a view,
// read through a table. Printing it, writing it as JSON and listing its keys
// go by the value it holds, with every property that value has, through an
// entry each of the view's tables carries.

interface Point { x: number; y?: number }
class K { x = 4; label = "k"; }
const loose = { z: "e", x: 1 };
const pts: Point[] = [loose, new K(), { x: 2, y: 3 }];
for (const p of pts) {
  console.log(p, JSON.stringify(p), Object.keys(p).join(","));
  const seen: string[] = [];
  for (const k in p) seen.push(k);
  console.log(seen.join(","));
}
console.log(pts);
console.log(JSON.stringify({ all: pts }), JSON.stringify(pts, null, 2));
const holder = { inner: { deep: { p: pts[0] } } };
console.log(holder);

interface Meta { a?: number }
const wide = { a: 1, rtp: 5 };
const viewed = wide as Meta;
console.log(viewed === (wide as Meta), JSON.stringify(viewed));
viewed.a = 7;
console.log(wide.a, viewed);
