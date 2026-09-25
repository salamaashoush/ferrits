// A generator driven by the `for...of` that made it runs in that loop's
// function: each `yield` jumps into the loop body and the next turn jumps back.
// Every shape below must print what node prints, including the ones that
// keep the generator object because something could tell the difference.

function* count(n: number): Generator<number> {
  for (let i = 0; i < n; i++) yield i;
}

function* words(prefix: string, n: number): Generator<string> {
  for (let i = 0; i < n; i++) yield `${prefix}-${i}`;
}

function* twice(a: number, b: number): Generator<number> {
  yield a;
  if (a === b) return;
  yield b;
  yield a + b;
}

class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}

function* points(n: number): Generator<Point> {
  for (let i = 0; i < n; i++) yield new Point(i, i * i);
}

function* guarded(n: number): Generator<number> {
  try {
    for (let i = 0; i < n; i++) yield i;
  } finally {
    console.log("guarded closed");
  }
}

function* failing(n: number): Generator<number> {
  for (let i = 0; i < n; i++) {
    if (i === 2) throw new Error(`failed at ${i}`);
    yield i;
  }
}

function* counters(n: number): Generator<() => number> {
  for (let i = 0; i < n; i++) {
    const at = i;
    yield () => at * 10;
  }
}

function* each(xs: string[]): Generator<string> {
  for (const x of xs) yield x.toUpperCase();
}

function* ticking(n: number): Generator<number> {
  let ticks = 0;
  const tick = () => ++ticks;
  for (let i = 0; i < n; i++) yield tick() * 100 + i;
}

let sum = 0;
for (const v of count(5)) sum += v;
console.log("sum", sum);

const seen: string[] = [];
for (const w of words("w", 3)) seen.push(w);
console.log(seen.join(","));

for (const v of twice(2, 3)) console.log("twice", v);
for (const v of twice(4, 4)) console.log("once", v);

let far = 0;
for (const p of points(4)) far += p.x + p.y;
console.log("points", far);

for (const v of count(100)) {
  if (v === 3) break;
  console.log("until", v);
}

for (const v of guarded(5)) {
  if (v === 1) break;
  console.log("guarded", v);
}

try {
  for (const v of failing(5)) console.log("failing", v);
} catch (e) {
  console.log("caught", (e as Error).message);
}

try {
  for (const v of count(5)) {
    if (v === 2) throw new Error("from the body");
    console.log("body", v);
  }
} catch (e) {
  console.log("caught", (e as Error).message);
}

let nested = 0;
for (const a of count(3)) {
  for (const b of count(a + 1)) nested += a * 10 + b;
}
console.log("nested", nested);

const made: number[] = [];
for (const f of counters(3)) made.push(f());
console.log("closures", made.join(","));

console.log("spread", [...count(4)].join(","));

const letters = ["a", "b", "c"];
for (const l of each(letters)) console.log("each", l);
console.log("letters", letters.join(""));
for (const t of ticking(3)) console.log("ticking", t);

const kept = count(3);
kept.next();
for (const v of kept) console.log("resumed", v);

async function consume(): Promise<number> {
  let total = 0;
  for (const v of count(4)) {
    await Promise.resolve();
    total += v;
  }
  return total;
}
consume().then((t) => console.log("async", t));
