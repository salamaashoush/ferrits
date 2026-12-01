// BigInt vs number ordering comparisons, globalThis constructors/functions,
// and keyof {} type resolution.

function show(label: string, b: bigint, n: number): void {
  console.log(
    label,
    b < n,
    b <= n,
    b > n,
    b >= n,
    n < b,
    n <= b,
    n > b,
    n >= b,
  );
}

// Inline bigints vs special doubles
show("zero-pos0", 0n, 0);
show("zero-neg0", 0n, -0);
show("zero-nan", 0n, NaN);
show("zero-inf", 0n, Infinity);
show("zero-ninf", 0n, -Infinity);
show("zero-frac+", 0n, 0.5);
show("zero-frac-", 0n, -0.5);
show("zero-sub+", 0n, 5e-324);
show("zero-sub-", 0n, -5e-324);
show("neg1-frac-", -1n, -0.5);
show("neg1-neg1", -1n, -1);
show("pos1-frac+", 1n, 1.5);
show("pos2-frac+", 2n, 1.5);

// Precision boundaries around 2^53 (inline 62-bit bigints)
const p53 = 9007199254740992; // 2^53
show("p53-minus1", 9007199254740991n, p53);
show("p53-eq", 9007199254740992n, p53);
show("p53-plus1", 9007199254740993n, p53);
show("n53-minus1", -9007199254740993n, -p53);
show("n53-eq", -9007199254740992n, -p53);
show("n53-plus1", -9007199254740991n, -p53);

// Heap bigints (> 2^62) vs doubles across bit lengths & shifts
const p63 = 9223372036854775808; // 2^63 (exact double)
show("p63-minus1", (1n << 63n) - 1n, p63);
show("p63-eq", 1n << 63n, p63);
show("p63-plus1", (1n << 63n) + 1n, p63);
show("n63-minus1", -(1n << 63n) - 1n, -p63);
show("n63-eq", -(1n << 63n), -p63);
show("n63-plus1", -(1n << 63n) + 1n, -p63);

const p100 = 2 ** 100;
show("p100-minus1", (1n << 100n) - 1n, p100);
show("p100-eq", 1n << 100n, p100);
show("p100-plus1", (1n << 100n) + 1n, p100);
show("n100-plus1", -(1n << 100n) + 1n, -p100);
show("n100-eq", -(1n << 100n), -p100);
show("n100-minus1", -(1n << 100n) - 1n, -p100);

// Large double with non-zero mantissa bits spanning multiple 32-bit limbs
const bigVal = (1n << 90n) + (1n << 70n) + (1n << 50n);
const bigDbl = Number(bigVal);
show("multi-eq", bigVal, bigDbl);
show("multi-plus1", bigVal + 1n, bigDbl);
show("multi-minus1", bigVal - 1n, bigDbl);
show("big-vs-nan", bigVal, NaN);
show("big-vs-inf", bigVal, Infinity);
show("big-vs-ninf", bigVal, -Infinity);
show("big-vs-small", bigVal, 0.25);
show("nbig-vs-small", -bigVal, -0.25);
show("huge-vs-max", 1n << 1024n, Number.MAX_VALUE);
show("nhuge-vs-nmax", -(1n << 1024n), -Number.MAX_VALUE);

// globalThis constructors & functions + keyof {}
type EmptyKeys = keyof {};
const arr = new globalThis.Array<number>(3);
arr[0] = globalThis.Number("42");
console.log(
  arr.length,
  arr[0],
  globalThis.String(123),
  globalThis.Boolean(1),
  globalThis.BigInt("99"),
  globalThis.parseInt("ff", 16),
  globalThis.isNaN(NaN),
  new globalThis.Error("boom").message,
  new globalThis.URL("https://example.com/a").pathname,
  new globalThis.Intl.NumberFormat("en-US").format(1234),
);
const loc: Intl.LocalesArgument = "en-US";
console.log(loc);

// Union number | bigint comparisons
function cmpUnion(a: number | bigint, b: number | bigint): void {
  console.log("u:", a < b, a <= b, a > b, a >= b);
}
cmpUnion(5, 5n);
cmpUnion(5.5, 5n);
cmpUnion(1n << 70n, 2 ** 70);
cmpUnion((1n << 70n) + 1n, 2 ** 70);
cmpUnion(NaN, 0n);

// First-class Array.isArray value
const checkArr: (x: unknown) => boolean = Array.isArray;
console.log("isArr:", checkArr([1, 2]), checkArr("nope"), checkArr(42));

// Boolean ordering
for (const a of [false, true]) {
  for (const b of [false, true]) {
    console.log("bool:", a, b, a < b, a <= b, a > b, a >= b);
  }
}
