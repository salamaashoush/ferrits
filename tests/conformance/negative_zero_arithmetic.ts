// `*`, `%` and negation over whole numbers answer `-0` from operands that are
// not: `0 * -5`, `-6 % 3` and `-0`. An integer has no negative zero, so each
// is held as one only where the sign cannot arise or nothing reads it, and
// every line below prints what node prints.

function values(): number[] {
  const xs: number[] = [];
  for (let i = -6; i <= 6; i += 3) xs.push(i);
  return xs;
}

const xs = values();
let zero = 0;
for (let i = 0; i < 2; i++) zero = zero + 0;

// Products that keep the sign of zero.
for (const x of xs) {
  const p = zero * x;
  const q = x * zero;
  let r = x;
  r *= zero;
  console.log(x, p, q, r, Object.is(p, -0), 1 / q);
}

// A positive factor and a square cannot answer `-0` from an integer.
for (const x of xs) {
  const doubled = x * 2;
  const square = x * x;
  let scaled = x;
  scaled *= 3;
  console.log(doubled, square, scaled, Object.is(square, -0));
}

// Remainders, kept, compared, summed and indexed with.
const table = [10, 11, 12];
let sum = 0;
let hits = 0;
for (const x of xs) {
  const r = x % 3;
  if (x % 3 === 0) hits++;
  sum = sum + (x % 3);
  sum += x % 4;
  const at = table[Math.abs(x) % 3];
  console.log(r, Object.is(r, -0), x % 3 | 0, at, -(x % 3), x % -4);
}
console.log(sum, hits);

// A sum whose other side may itself be `-0` keeps its sign.
for (const x of xs) {
  const both = (x % 3) + (x % 2);
  const diff = (x % 3) - 0;
  const neg = -x;
  console.log(both, diff, neg, Object.is(both, -0), Object.is(diff, -0), Object.is(neg, -0));
}

// Through a `const` divisor, a negative literal and a conditional.
const M = 7;
for (const x of xs) {
  const a = x % M;
  const b = (x < 0 ? x % 3 : x * 1) === 0;
  const c = !(x % 3);
  console.log(a, b, c, `${x % 3}`, String(x * zero));
}

// A binding every read of which is blind to the sign may lose it; one read
// that is not, anywhere, keeps it.
for (const x of xs) {
  const kept = x % 3;
  const blindly = x % 3;
  const later = () => kept;
  console.log(later(), Object.is(later(), -0), blindly === 0 ? "zero" : "nonzero", `${blindly}`, "at " + blindly);
  let acc = 0;
  acc = (acc + x) % 5;
  console.log(acc, 1 / acc);
  let quiet = 0;
  quiet = (quiet + x) % 5;
  if (quiet < 0) quiet += 5;
  console.log(quiet > 2, [10, 11, 12, 13, 14][quiet]);
  const hidden = x * zero;
  const box = { hidden };
  console.log(Object.is(box.hidden, -0));
  let product = 1;
  product *= x * zero;
  console.log(1 / product);
  let wrapped = x;
  wrapped %= 3;
  console.log(wrapped !== 0 ? wrapped : "none");
}
