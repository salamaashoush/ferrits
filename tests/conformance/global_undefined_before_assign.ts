// A module binding declared without an initialiser holds `undefined` until a
// function assigns it, and a function may read it first. An optional number
// is held as a double whose `undefined` is a spare NaN, so the global has to
// start as that NaN rather than as the zero every other global starts as:
// starting at zero, `quota ??= cores()` kept the zero and a cached count of
// cores read 0.
let quota: number | undefined;
let a: boolean | undefined;
let b: string | number | undefined;
let c: bigint | undefined;
let d: unknown;
let e: { x: number } | undefined;
let f: number[] | undefined;
let g: number | null | undefined;
let h: (() => number) | undefined;
var j: number | undefined;

const cores = (): number => {
  quota ??= Infinity;
  return Math.max(1, Math.min(32, quota));
};

function read(): void {
  console.log(a, b, c, d, e, f, g, h, j);
  console.log(a ?? "A", b ?? "B", c ?? "C", d ?? "D", e ?? "E", f ?? "F", g ?? "G", h ?? "H", j ?? "J");
  a ??= true;
  b ??= 1;
  c ??= 2n;
  d ??= "d";
  e ??= { x: 1 };
  f ??= [1];
  g ??= 3;
  h ??= () => 4;
  j ??= 5.5;
  console.log(a, b, c, d, e, f, g, h(), j);
}

console.log(cores(), quota);
read();

export {};
