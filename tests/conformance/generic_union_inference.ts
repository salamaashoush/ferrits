type Result<T> = { ok: true; value: T } | { ok: false; error: string };
function parse(s: string): Result<number> {
  const n = Number(s);
  return Number.isNaN(n) ? { ok: false, error: `bad: ${s}` } : { ok: true, value: n };
}
function map<T, U>(r: Result<T>, f: (t: T) => U): Result<U> {
  return r.ok ? { ok: true, value: f(r.value) } : r;
}
for (const s of ["12", "x", "3.5"]) {
  const r = map(parse(s), (n) => n * 2);
  console.log(r.ok ? r.value : r.error);
}
type Box<T> = { value: T };
function mapBox<T, U>(b: Box<T>, f: (t: T) => U): Box<U> { return { value: f(b.value) }; }
const boxed: Box<number> = { value: Number("3.5") };
console.log(mapBox(boxed, (n) => n * 2).value);
