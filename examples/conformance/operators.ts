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

// `satisfies` checks and changes nothing; `as const` asks for the narrowest
// type, which for everything here is the one it already had.
const cfg = { retries: 3, name: "svc" } satisfies { retries: number; name: string };
console.log(cfg.retries, cfg.name);
const frozen = [10, 20] as const;
console.log(frozen[0], frozen[1], (5 as const), ("lit" as const));

// A spread is the source's fields written out, because both layouts are known
// here: nothing enumerates anything at run time. A later property wins.
const base = { x: 1, y: "two" };
const wider = { ...base, z: true };
console.log(wider.x, wider.y, wider.z);
const over = { ...base, x: 9 };
console.log(over.x, over.y);
const under = { w: 0, ...base };
console.log(under.w, under.x, under.y);

// A rest binding is `slice` from where the named elements stopped.
const five = [1, 2, 3, 4, 5];
const [one, two, ...more] = five;
console.log(one, two, more.length, more[0], more[2]);
const [, skipped, ...after] = five;
console.log(skipped, after.length);

// `delete` on a property whose type admits `undefined` stores one, which is
// what reading it afterwards has to say. On one that does not, it is refused.
const opt: { a?: number; b: string } = { a: 1, b: "keep" };
console.log(opt.a, opt.b);
console.log(delete opt.a);
console.log(opt.a, opt.b, opt.a === undefined);

// `f?.()` puts the link on the callee, and `o.m?.()` on the property. The
// value comes out of a call so that neither compiler narrows the union away
// before the `?.` is reached.
function pick(on: boolean): ((x: number) => number) | undefined {
  if (on) return (x: number) => x * 2;
  return undefined;
}
console.log(pick(false)?.(1));
console.log(pick(true)?.(21));
const holder: { run?: () => string } = {};
console.log(holder.run?.());
const holder2: { run?: () => string } = { run: () => "ran" };
console.log(holder2.run?.());

// Element targets take the same path as locals.
const arr = [1, 2, 3, 4];
arr[0] &= 3; arr[1] **= 2; arr[2] <<= 4; arr[3] >>>= 1;
console.log(arr[0], arr[1], arr[2], arr[3]);

// `+` with a string on one side converts the other, whatever it is. What has a
// string form is the builder's list and not a second one beside it: an array,
// a view and a class instance were refused by the checker and converted by the
// builder, so these were type errors here and answers everywhere else.
class Labelled {
  n: number;
  constructor(n: number) { this.n = n; }
  toString(): string { return `Labelled(${this.n})`; }
}
class Plain {
  n: number;
  constructor(n: number) { this.n = n; }
}
const nums: number[] = [1, 2];
const nested: string[][] = [["a", "b"], ["c"]];
console.log("arr    " + nums, nums + " on the left");
console.log("nested " + nested);
console.log("view   " + new Uint8Array([3, 4]));
console.log("buffer " + Buffer.from("hi"));
console.log("object " + { x: 1 });
console.log("class  " + new Labelled(3), "plain  " + new Plain(4));
console.log("error  " + new Error("boom"));
