// A loop over a counter declared before it, which the body may step forward,
// is emitted twice the way a computed range is: once behind `i >= 0 &&
// to <= a.length`, tested after the initialiser runs, with the accesses
// unchecked, and once as it was. An access after the body's first step may be
// at `to`, so it stays checked. Every case here is one the test has to send
// to the second copy, or an access it must leave alone. No body calls
// anything, since a call keeps a loop from being versioned at all.
const bytes = new Uint8Array(12);
for (let k = 0; k < bytes.length; k++) bytes[k] = k % 4 === 3 ? 92 : 65 + k;

function scan(from: number, limit: number): string {
  let i = from;
  const short = Math.min(limit, i + 8);
  let seen = "";
  let skipped = 0;
  for (i++; i < short; i++) {
    const c = bytes[i];
    seen += c === undefined ? "u" : `${c},`;
    if (c === 92) {
      skipped++;
      i++;
    }
  }
  return `${seen}${skipped}@${i}`;
}
console.log(scan(0, bytes.length));
console.log(scan(-3, bytes.length));
console.log(scan(5, 40));
console.log(scan(-10, 2));
console.log(scan(0.5, bytes.length));

// Read after the step: at the last turn `i` is `to`, past the end.
function after(from: number): string {
  let i = from;
  let out = "";
  const to = bytes.length;
  for (; i < to; i++) {
    i++;
    out += `${bytes[i]},`;
  }
  return out;
}
console.log(after(0));
console.log(after(1));

// `+=` by a whole number is a step forward too.
function pairs(xs: number[], from: number): number {
  let i = from;
  let s = 0;
  const to = xs.length;
  for (; i < to; i++) {
    s += xs[i] ?? 100;
    i += 1;
  }
  return s;
}
console.log(pairs([1, 2, 3, 4, 5], 0), pairs([1, 2, 3, 4, 5], -2));

// A step inside a nested loop runs in an order the text does not show.
function nested(from: number): string {
  let i = from;
  let out = "";
  const to = 6;
  for (; i < to; i++) {
    out += `${bytes[i] ?? "u"},`;
    for (let k = 0; k < 2; k++) i++;
  }
  return out;
}
console.log(nested(0), nested(-1));

// A step back is not a step forward.
function back(from: number): string {
  let i = from;
  let n = 0;
  let out = "";
  const to = 5;
  for (; i < to; i++) {
    out += `${bytes[i] ?? "u"},`;
    if (n++ === 1) i -= 3;
  }
  return out;
}
console.log(back(0));

// The array the range is tested against moved inside the loop.
function moved(from: number): string {
  let xs = [10, 20, 30, 40];
  let i = from;
  let out = "";
  const to = 4;
  for (; i < to; i++) {
    out += `${xs[i] ?? "u"},`;
    if (i === 1) xs = [7];
  }
  return out;
}
console.log(moved(0));

// An initialiser that sets the counter is what the test reads.
function reset(start: number): string {
  let i = 99;
  let out = "";
  const to = 4;
  for (i = start; i < to; i++) out += `${bytes[i] ?? "u"},`;
  return out;
}
console.log(reset(1), reset(-2));
