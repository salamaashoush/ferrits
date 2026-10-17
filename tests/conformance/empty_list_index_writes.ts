// An empty list filled by index rather than by `push`, and one made at its
// length: each holds what is written into it, as `tsc`'s evolving array does
// for `[]`. Effect fills `new Array(n)` this way throughout.
function make(n: number, f: (i: number) => string): string[] {
  const out = [];
  for (let i = 0; i < n; i++) out[i] = f(i);
  return out;
}
function sized(n: number, f: (i: number) => string): [string, ...string[]] {
  const out = new Array(n);
  for (let i = 0; i < n; i++) out[i] = f(i);
  return out as [string, ...string[]];
}
console.log(make(2, (i) => "x" + i), sized(3, (i) => "y" + i));

export {};
