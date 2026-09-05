// `function*`, which is the same machinery `async function` uses: the body is
// split at every suspension point, what is live across one is spilled into a
// heap frame, and resuming is a call. What differs is who drives it. A task is
// driven by the scheduler when a promise settles; a generator is driven by
// whoever asks for the next value, and may never be driven to the end.

function* counter(n: number): Generator<number> {
  for (let i = 0; i < n; i++) {
    yield i * 10;
  }
}

function* words(): Generator<string> {
  yield "a";
  yield "b";
  yield "c";
}

// The value is carried as raw bits, so an integer has to widen to a double
// before it is packed. Without that, `yield i * 10` handed over its own bit
// pattern and 10 arrived as 5e-323.
function* mixedWidths(): Generator<number> {
  yield 0;
  yield 1;
  yield -7;
  yield 2000000;
  yield 0.5;
}

// A local live across a `yield` lives in the frame rather than a register,
// exactly as one live across an `await` does.
function* running(xs: number[]): Generator<string> {
  let total = 0;
  let seen = "";
  for (const x of xs) {
    total = total + x;
    seen = seen + x;
    yield seen + "=" + total;
  }
}

// Nothing says a generator has to end.
function* naturals(): Generator<number> {
  let i = 0;
  while (true) {
    yield i;
    i = i + 1;
  }
}

// An early `return` ends it.
function* upTo(limit: number): Generator<number> {
  let i = 0;
  while (true) {
    if (i >= limit) { return; }
    yield i;
    i = i + 1;
  }
}

for (const v of counter(4)) { console.log("counter", v); }
for (const w of words()) { console.log("word", w); }
for (const m of mixedWidths()) { console.log("width", m); }
for (const r of running([1, 2, 3])) { console.log("running", r); }
for (const u of upTo(3)) { console.log("upTo", u); }

// Driving one by hand. `next()` answers `{ value, done }`.
const g = counter(2);
const a = g.next();
const b = g.next();
const c = g.next();
console.log(a.value, a.done, b.value, b.done, c.value, c.done);

// Stopping early leaves the generator suspended, holding whatever its frame
// held at the `yield` it stopped at.
let taken = 0;
for (const n of naturals()) {
  if (n >= 5) { break; }
  taken = taken + n;
}
console.log("taken:", taken);

// Two generators from the same function run independently.
const g1 = counter(3);
const g2 = counter(3);
console.log(g1.next().value, g2.next().value, g1.next().value, g2.next().value);

// A generator handed around as a value.
function firstTwo(src: Generator<string>): string {
  const x = src.next().value;
  const y = src.next().value;
  return (x === undefined ? "-" : x) + (y === undefined ? "-" : y);
}
console.log(firstTwo(words()));

// A generator whose element is a union hands over a member of it, and what
// arrives is that member: `yield "a"` writes the tag the value's own type
// picks, and so does the `yield*` that delegates to an array of them.
function* mixed(): Generator<string | number> {
  yield "a";
  yield 1;
  yield* ["b", "c"];
  yield 2.5;
}
for (const v of mixed()) {
  console.log(typeof v === "string" ? "str " + v : "num " + v);
}
