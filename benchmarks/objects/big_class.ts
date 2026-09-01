// A class with sixteen fields, of which a walk touches four. What that costs
// is the stride: the four live fields are spread across the whole object, so
// each one is a separate cache line at this size.
class Wide {
  a: number; b: number; c: number; d: number;
  e: number; f: number; g: number; h: number;
  i: number; j: number; k: number; l: number;
  m: number; n: number; o: number; p: number;
  constructor(v: number) {
    this.a = v; this.b = v; this.c = v; this.d = v;
    this.e = v; this.f = v; this.g = v; this.h = v;
    this.i = v; this.j = v; this.k = v; this.l = v;
    this.m = v; this.n = v; this.o = v; this.p = v;
  }
}

const N = 1000000;
const xs: Wide[] = [];
for (let i = 0; i < N; i++) xs.push(new Wide(i));

const start = Date.now();
let s = 0;
for (let pass = 0; pass < 8; pass++) {
  for (let i = 0; i < N; i++) { const w = xs[i]!; s += w.a + w.h + w.i + w.p; }
}
console.log("big_class:" + (Date.now() - start));
console.log("check:" + s);
