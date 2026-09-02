// tsc-diverges: TS2845 -- `0 === -0` is `true` at run time in every engine, and
// tsc calls the comparison one that "will always return 'false'". It reads the
// two as the literal types `0` and `-0` and takes them for different values,
// which is the one place its literal types and the language disagree. The line
// is here because that comparison is exactly what `Object.is` differs from.
//
// `Object.is` and the list of an object's own property names.
//
// `Object.is` is the one comparison in the language that is not `===`, and it
// differs in exactly two places: NaN is the same value as itself, and the two
// zeroes are not the same value as each other. Both are bit patterns rather
// than comparisons, which is why neither falls out of the operator.

console.log(Object.is(1, 1), Object.is(1, 2));
console.log(Object.is(NaN, NaN), NaN === NaN);
console.log(Object.is(0, -0), 0 === -0);
console.log(Object.is(-0, -0), Object.is(0, 0));

// Through a binding rather than a literal, which is where the number's
// representation has to have kept the sign it was written with.
const zero = 0;
const minus = -0;
console.log(Object.is(zero, minus), Object.is(minus, minus));
console.log(Object.is(1 / minus, -Infinity));

console.log(Object.is("a", "a"), Object.is("a", "b"));
console.log(Object.is(true, true), Object.is(true, false));

// Every own property here is enumerable, there being no way in this subset to
// define one that is not, so these two answer the same list in the same order.
const rec = { b: 1, a: 2, c: 3 };
console.log(Object.getOwnPropertyNames(rec).join(","));
console.log(Object.keys(rec).join(","));
console.log(Object.getOwnPropertyNames(rec).length === Object.keys(rec).length);

// `Object.hasOwn`, which a layout answers three ways. A name written out is
// decided at compile time from the field list; a name computed is a search of
// that list; and a layout with an optional property carries a word saying
// which of them this object was actually given, so neither answer is a
// constant there.
console.log(Object.hasOwn(rec, "a"), Object.hasOwn(rec, "z"));
const which = "b";
console.log(Object.hasOwn(rec, which), Object.hasOwn(rec, which + "b"));

const partial: { x?: number; y: number } = { y: 2 };
const whole: { x?: number; y: number } = { x: 1, y: 2 };
console.log(Object.hasOwn(partial, "x"), Object.hasOwn(partial, "y"));
console.log(Object.hasOwn(whole, "x"), Object.hasOwn(whole, "y"));
const key = "x";
console.log(Object.hasOwn(partial, key), Object.hasOwn(whole, key));

// A record's entries are its properties, so it answers from its table.
const table: Record<string, number> = { one: 1, two: 2 };
console.log(Object.hasOwn(table, "one"), Object.hasOwn(table, "three"));

// `Object.assign`, in the two forms this compiler builds. Where every source
// property is already on the target the stores land in the object the caller
// is holding, which is what node does and the only form the identity shows in;
// where a source brings a property the target has not got, the answer is the
// merged layout and the target has to be written at the call.
//
// The results go through `JSON.stringify` rather than being printed: bun has
// its own object formatting and this file is exact on all three engines.
const base = { x: 1, y: 2 };
const over = { y: 5, z: 7 };
console.log(JSON.stringify(Object.assign({}, base, over)));
console.log(JSON.stringify(Object.assign({ w: 0 }, base)));
console.log(Object.keys(Object.assign({}, base, over)).join(","));

type Conf = { host: string; port?: number };
const conf: Conf = { host: "a", port: 1 };
const answered = Object.assign(conf, { host: "b" });
console.log(JSON.stringify(answered), JSON.stringify(conf), answered === conf);
// A property the source records as absent is not an own property there, so it
// is not copied and the target keeps the port it had.
const hostOnly: Conf = { host: "c" };
console.log(JSON.stringify(Object.assign(conf, hostOnly)), conf.port);

// A class instance is a layout that cannot grow a property either, so the
// mutating form is the only one, and a source property the class has not got
// is a compile error naming it.
class Endpoint {
  host = "";
  port?: number;
  constructor(o: Conf) {
    Object.assign(this, o);
  }
}
const one = new Endpoint({ host: "h", port: 8080 });
const two = new Endpoint({ host: "j" });
console.log(one.host, one.port, two.host, two.port);

// `Object.fromEntries` answers a record: the keys are the array's, and nothing
// knows them until it runs.
const pairs: [string, number][] = [["k", 1], ["j", 2], ["k", 3]];
console.log(JSON.stringify(Object.fromEntries(pairs)));
console.log(JSON.stringify(Object.fromEntries(Object.entries(base))));

// `Reflect`, which here is the same questions asked with the name as a value.
// An own property is the only kind there is, so `has` and `ownKeys` are
// `Object.hasOwn` and `Object.keys` rather than a second answer to each.
const held = { a: 1, b: 2 };
console.log(Reflect.get(held, "a"), Reflect.has(held, "a"), Reflect.has(held, "z"));
console.log(Reflect.ownKeys(held).join(","), Reflect.set(held, "a", 9), held.a);

const maybe: { x?: number; y: number } = { y: 2 };
console.log(Reflect.get(maybe, "x"), Reflect.has(maybe, "x"));
console.log(Reflect.set(maybe, "x", 7), Reflect.get(maybe, "x"), Reflect.has(maybe, "x"));
console.log(Reflect.deleteProperty(maybe, "x"), Reflect.has(maybe, "x"));

// Over a record the name may be computed: every entry holds the same type, so
// which one was asked for does not change what the answer is.
const counts: Record<string, number> = { p: 1, q: 2 };
const which2 = "p";
console.log(Reflect.get(counts, which2), Reflect.has(counts, which2));
console.log(Reflect.set(counts, "r", 3), Reflect.get(counts, "r"));
console.log(Reflect.deleteProperty(counts, "p"), Reflect.ownKeys(counts).join(","));
