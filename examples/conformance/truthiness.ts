// What JavaScript calls a condition, which is every value rather than a
// boolean, and the two halves `&&` and `||` hand back.
//
// `a && b` answers `a` only where `a` was falsy and `a || b` only where it was
// truthy, so each contributes half of its left operand. For a `boolean` that
// half is one of the two values and nothing else, which is why `false` and
// `true` are types here: without them the whole of `boolean` came along and
// `(!short && long) || plain` read `boolean | string | undefined` where it is
// `string | undefined`.
//
// The conditions are what a condition can be rather than what one usually is.
// A branch on the word rather than on its truth made every string true, the
// empty one included, and refused to assemble at all where the word was a
// pointer.
function describe(v: string | undefined): string {
  if (v) {
    return "truthy:" + v;
  }
  return "falsy";
}

console.log(describe("x"));
console.log(describe(""));
console.log(describe(undefined));

interface Meta {
  beforeLongHelp?: string;
  beforeHelp?: string;
}

function before(short: boolean, meta: Meta): string[] {
  const lines: string[] = [];
  const text = (!short && meta.beforeLongHelp) || meta.beforeHelp;
  if (text) {
    lines.push(text);
  }
  return lines;
}

console.log(JSON.stringify(before(false, { beforeLongHelp: "long", beforeHelp: "short" })));
console.log(JSON.stringify(before(true, { beforeLongHelp: "long", beforeHelp: "short" })));
console.log(JSON.stringify(before(false, { beforeHelp: "short" })));
console.log(JSON.stringify(before(false, { beforeLongHelp: "long" })));
console.log(JSON.stringify(before(true, { beforeLongHelp: "long" })));
console.log(JSON.stringify(before(false, {})));

// Each half on its own, so which of the two a `boolean` contributes is
// observable rather than inferred from the line above.
function half(b: boolean): string {
  const l = b && "left";
  const r = b || "right";
  return `${String(l)}/${String(r)}`;
}
console.log(half(true));
console.log(half(false));

// A loop tests its condition the same way a branch does, and a number, a
// string and an object are all conditions.
let taken = "";
let left = "abc";
while (left) {
  taken += left.slice(0, 1);
  left = left.slice(1);
}
console.log(`while:${taken}`);

for (let n = 3; n; n--) {
  taken += String(n);
}
console.log(`for:${taken}`);

let d = 0;
do {
  d++;
} while (d < 3 && "keep going");
console.log(`do:${d}`);

// Every falsy value there is, through a union and on its own. `NaN` is the one
// that is not equal to zero and is falsy anyway, which an unordered compare
// answers the other way.
const mixed: (string | number | boolean)[] = ["", "a", 0, 1, -0, false, true];
for (const m of mixed) {
  console.log(m ? "t" : "f");
}
const notANumber = Number("nope");
console.log(notANumber ? "t" : "f");
console.log(0 / 0 ? "t" : "f");

// An object is truthy whatever is in it, an empty one included.
const empty: string[] = [];
const bag: Record<string, string> = {};
console.log(empty ? "t" : "f", bag ? "t" : "f");

// A `number` that may be absent, which is the one shape whose falsy values a
// pointer test cannot answer: it is a double with two spare NaN payloads
// standing for the absence rather than a box, so `0` and `NaN` have to come
// out false alongside it and not merely "present". `a[i]` over a number array
// is the ordinary way to hold one.
function level(n: number | undefined): string {
  if (n) {
    return "n=" + String(n);
  }
  return "falsy";
}
const levels: number[] = [0, 1, -0, 2];
for (let i = 0; i < 5; i++) {
  console.log(level(levels[i]));
}
console.log(level(NaN), level(undefined), level(0));

const maybeZero: number | undefined = 0;
const maybeNull: number | null = 0;
console.log(maybeZero ? "t" : "f", maybeNull ? "t" : "f");
console.log(maybeZero || 99, maybeZero ?? 99);
console.log(String(maybeZero && 99));
let counted: number | undefined = 0;
while (counted) {
  counted = undefined;
}
console.log("while did not run:", counted === 0);

// The same test written as a call, which is what a program reaches for where
// the condition has to be a value rather than a branch. It takes whatever it
// is given: the table writes `_` in that position because there is no type it
// could name that would be true.
console.log(Boolean(1), Boolean(0), Boolean(-0), Boolean(NaN));
console.log(Boolean(""), Boolean("a"), Boolean("0"));
console.log(Boolean(true), Boolean(false), Boolean(null), Boolean(undefined));

const boxed: unknown = 0;
const emptyish: string | undefined = undefined;
const zeroish: number | undefined = 0;
const falseish: boolean | undefined = false;
console.log(Boolean(boxed), Boolean(emptyish), Boolean(zeroish), Boolean(falseish));

const bools: (string | number)[] = ["", "a", 0, 1];
console.log(bools.map((v) => Boolean(v)));
console.log([1, 0, 2, NaN].filter((n) => Boolean(n)));
