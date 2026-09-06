// A symbol is a value whose whole content is that it is not any other value,
// so the identity is the pointer and two `Symbol("a")` are two symbols. The
// description is a label `toString` reads and never a key: every property key
// here is a string, which is what `unique symbol` stays being.

const a: symbol = Symbol("a");
const b: symbol = Symbol("a");
console.log(a === b, a === a, b === b);

// The description, which `Symbol()` does not have. `undefined` and the empty
// string are two different answers.
const bare: symbol = Symbol();
const empty: symbol = Symbol("");
console.log(bare.description === undefined, empty.description === "");
console.log(a.toString(), bare.toString(), empty.toString());

// `String` is the one conversion a symbol has. Node throws for `${sym}` and
// for `sym + ""`, so neither is written here.
console.log(String(a), String(bare));

// The registry is the one place two symbols are the same one, and `keyFor`
// answers for those and for no others.
const k1: symbol = Symbol.for("shared");
const k2: symbol = Symbol.for("shared");
console.log(k1 === k2, Symbol.keyFor(k1) === "shared");
console.log(Symbol.keyFor(a) === undefined);

// `typeof`, which is the name the standard gives it.
console.log(typeof a, typeof Symbol.for("x"));

// Held in the containers, counted like anything else the allocator hands out.
const xs: Array<symbol> = [Symbol("x"), Symbol("y"), a];
console.log(xs.length, xs[2] === a, xs[0] === xs[1]);
console.log(xs.map((s) => s.toString()).join(","));

const m = new Map<string, symbol>();
m.set("one", a);
m.set("two", b);
console.log(m.size, m.get("one") === a, m.get("two") === a);

// Printed, which is `toString`'s answer bare rather than quoted, at any depth.
console.log(a);
console.log([a, bare]);

// Passed and answered, and narrowed by `typeof` out of an `unknown`.
function nameOf(s: symbol): string {
  return s.description ?? "(none)";
}
function isSymbol(x: unknown): boolean {
  return typeof x === "symbol";
}
console.log(nameOf(a), nameOf(bare));
console.log(isSymbol(a), isSymbol("a"), isSymbol(1));

// Narrowed out of an `unknown`, which reads the word the box carries and then
// reaches the symbol's own surface.
function show(x: unknown): string {
  return typeof x === "symbol" ? x.toString() : "not one";
}
console.log(show(a), show(bare), show(42));
