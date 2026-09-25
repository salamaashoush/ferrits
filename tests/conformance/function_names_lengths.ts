// What a function reports of itself: a `bind` answers `bound f` and the
// length left after the arguments it supplied, a builtin held as a value its
// own name and the `length` node gives it, and a class the parameters its
// constructor writes before the first default, a TypeScript `?` counting and
// a class that wrote none reporting 0. Under `%o` a coroutine function adds
// its `Symbol.toStringTag`, and a generator's prototype is the object its
// calls inherit from.
function add(a: number, b: number): number { return a + b; }
const inc = add.bind(null, 1);
console.log(inc(2), inc.name, inc.length, inc);
const twice = inc.bind(null);
console.log(twice.name, twice.length, twice);
async function af(x: number): Promise<number> { return x; }
const baf = af.bind(null);
console.log(baf, baf.name, baf.length);
const arrow = ((x: number): number => x).bind(null);
console.log(arrow, arrow.name);
const m = Math.max;
console.log(m.name, m.length, m);
const p = parseInt;
console.log(p.name, p.length, p);
class K { constructor(a: number, b?: string) { void a; void b; } }
class D extends K {}
class E extends K { constructor(x: number, y = 2) { super(x); void y; } }
class N {}
console.log(K.length, D.length, E.length, N.length, K.name, D.name);
console.log(Error.length, TypeError.length, AggregateError.length);
function* gen(): Generator<number> { yield 1; }
function plain(a: number): number { return a; }
console.log("%o", af);
console.log("%o", gen);
console.log("%o", plain.bind(null));
console.log("%o", (x: number): number => x);
async function* ag(): AsyncGenerator<number> { yield 1; }
console.log("%o", ag);
console.log("%o", af.bind(null));
