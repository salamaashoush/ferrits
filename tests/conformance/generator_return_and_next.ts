// A generator's `return` value and what `next(v)` sends in, through a
// delegation and after the end.
function* counter(): Generator<number, string, number> {
  let total = 0;
  while (total < 10) {
    const got = yield total;
    total += got;
  }
  return `total ${total}`;
}
const g = counter();
console.log(g.next(0));
console.log(g.next(3));
console.log(g.next(4));
console.log(g.next(5));
console.log(g.next(1));

function* inner(): Generator<string, number, string> {
  const a = yield "first";
  const b = yield "second";
  return a.length + b.length;
}
function* outer(): Generator<string, string, string> {
  const n = yield* inner();
  const c = yield `inner returned ${n}`;
  return c;
}
const o = outer();
console.log(o.next("ignored"));
console.log(o.next("Salama"));
console.log(o.next("de"));
console.log(o.next("end"));
console.log(o.next("again"));

function* plain() {
  yield 1;
  yield 2;
  return "done";
}
for (const v of plain()) console.log(v);
const p = plain();
console.log(p.next(), p.next(), p.next(), p.next());

function* noReturn(): Generator<number> {
  yield 7;
}
const q = noReturn();
console.log(q.next(), q.next());

// What a generator returns is counted like what it yields: a string handed
// back and never read is still released.
function* names(): Generator<string, string[], undefined> {
  const seen: string[] = [];
  for (const n of ["a", "b"]) {
    seen.push(n.repeat(3));
    yield n;
  }
  return seen;
}
const r = names();
r.next();
r.next();
const last = r.next();
console.log(last.done, last.value);
const dropped = names();
dropped.next();
dropped.next();
dropped.next();
