// tsc-diverges: TS2532 -- `arr[0] &= 3` under an index this compiler proved
// inside the array keeps the plain element type. `tsc
// --noUncheckedIndexedAccess` has no such proof and always adds `undefined`,
// which is the same disagreement `array_growth.ts` declares for `+=`.
//
// Every operator, in both its binary and its assigning form.
//
// bun-diverges: JavaScriptCore's `pow` is not V8's, so `2 ** 0.5` is
// 1.4142135623730951 here and in node and 1.414213562373095 in bun. node is
// the reference the contract names, so what this file pins is node.
//
// The two were separate lists and the assigning one was seven short: `a &= 1`
// and `a **= 2` were refused where `a & 1` and `a ** 2` were not, in the
// checker and in the emitter both. And the one bitwise assignment that did
// exist did not wrap to 32 bits the way its binary form does, so `c >>>= 2` on
// -16 answered 4611686018427387900 where `c >>> 2` answered 1073741820.
//
// Both forms now go through the same lowering, which is what makes the pairs
// below the same question asked twice.
const ints: number[] = [0, 1, -1, 7, -7, 12, 255, -256, 65535, 2147483647, -2147483648];
const shifts: number[] = [0, 1, 3, 31, 32, 33];

for (const a of ints) {
  for (const b of ints) {
    console.log(a + b, a - b, a * b, a % (b === 0 ? 1 : b));
    console.log(a & b, a | b, a ^ b, ~a);
    console.log(a < b, a <= b, a > b, a >= b, a === b, a !== b);
  }
  for (const s of shifts) console.log(a << s, a >> s, a >>> s);
}

// The assigning forms, each against the binary one written out.
for (const a of ints) {
  for (const s of shifts) {
    let x = a; x <<= s; console.log(x === (a << s), x);
    let y = a; y >>= s; console.log(y === (a >> s), y);
    let z = a; z >>>= s; console.log(z === (a >>> s), z);
  }
  for (const b of ints) {
    let p = a; p += b; console.log(p === a + b, p);
    let q = a; q -= b; console.log(q === a - b, q);
    let r = a; r *= b; console.log(r === a * b, r);
    let u = a; u &= b; console.log(u === (a & b), u);
    let v = a; v |= b; console.log(v === (a | b), v);
    let w = a; w ^= b; console.log(w === (a ^ b), w);
    if (b !== 0) {
      let d = a; d /= b; console.log(d === a / b, d);
      let m = a; m %= b; console.log(m === a % b, m);
    }
  }
}

const fs: number[] = [0.5, -0.5, 2, 3, 0.25, 10];
for (const a of fs) {
  for (const b of fs) {
    let e = a; e **= b; console.log(e === a ** b, e);
  }
}

// The logical and nullish forms, which store only on one branch.
let n: number | null = null;
n ??= 5; console.log(n);
n ??= 9; console.log(n);
let t = true;
t &&= false; console.log(t);
t ||= true; console.log(t);

// Update expressions, prefix and postfix, and the value each produces.
let i = 5;
console.log(i++, i, ++i, i, i--, i, --i, i);
let g = 2.5;
console.log(g++, g, --g, g);

// The unary operators.
for (const a of ints) console.log(-a, +a, ~a, !a, typeof a);
console.log(typeof "s", typeof true, typeof undefined, void 0);

// Element targets take the same path as locals.
const arr = [1, 2, 3, 4];
arr[0] &= 3; arr[1] **= 2; arr[2] <<= 4; arr[3] >>>= 1;
console.log(arr[0], arr[1], arr[2], arr[3]);
