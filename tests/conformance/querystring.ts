// bun-diverges: bun's own inspector quotes a string with `"` where node uses
// `'`, keeps a trailing comma, and breaks an object across lines at a width
// node keeps on one. Every value here is the same value; what differs is how
// the two engines print one, which `examples/conformance/inspect.ts` already
// records. node is the contract.
// `node:querystring`, which is node's own and not the URL standard's.
//
// The lines worth pinning are the ones where it disagrees with
// `URLSearchParams`, because those are what a program can see: a name written
// twice answers an array rather than the last value, a parse answers an object
// made without a prototype and prints as one, the separator and the equals
// sign are arguments, and `unescape` answers a malformed escape unchanged
// where `decodeURIComponent` throws.
//
// `parse` is typed `Record<unknown>` here and `Dict<string | string[]>` under
// node's own declarations, which is the same set of values said two ways: a
// program has to ask which of the two it got either way, and asking is what
// the middle of this file does.
import querystring from "node:querystring";

const q = querystring.parse("a=1&b=two+words&a=3&c&d=");
console.log(q);
console.log(JSON.stringify(q));
console.log(Object.keys(q));

// A name seen once and a name seen twice, which is the whole reason the value
// is not simply a string.
const once = q.b;
const twice = q.a;
if (typeof once === "string") {
  console.log("once", once, once.length);
}
if (Array.isArray(twice)) {
  console.log("twice", twice.length, twice[0], twice[1]);
}

// The separator and the equals sign, which node takes as arguments and the URL
// standard does not have at all.
console.log(querystring.parse("a=1;b=2", ";"));
console.log(querystring.parse("a:1|b:2", "|", ":"));

// The escapes. `escape` is `encodeURIComponent` byte for byte, and `unescape`
// is the decode with a fallback rather than a throw.
console.log(querystring.escape("a b+c/d~e*f(g)h!i'j.k-l_m"));
console.log(querystring.escape("ünïcode"));
console.log(querystring.unescape("a%20b+c%2Fd"));
console.log(querystring.unescape("%E2%82%AC"));
console.log(querystring.unescape("%zz"));

// `+` is a space in a parse and is not in an `unescape`, which is the one
// place the two decoders differ.
console.log(querystring.parse("a+b=c+d"));

// The writer. An object written at the call and a parse's answer go through
// the same member; an empty array writes nothing at all, which is the one case
// where a name disappears.
console.log(querystring.stringify({ a: 1, b: "x y", c: [1, 2], d: true, e: "" }));
console.log(querystring.stringify(q));
console.log(querystring.stringify({ a: [] as string[], b: "kept" }));
console.log(querystring.stringify({ a: "1", b: "2" }, ";", ":"));

const env: Record<string, string> = { one: "1", two: "two words" };
console.log(querystring.stringify(env));

// The empty cases, each of which has bitten a parser written by hand: nothing
// at all, a pair with no name, two separators in a row, and a value carrying
// the equals sign it was split on.
console.log(querystring.parse(""));
console.log(querystring.parse("&&"));
console.log(querystring.parse("=v"));
console.log(querystring.parse("a=b=c"));
console.log(querystring.parse("%41=%42"));

// A thousand names is node's own limit and it is a limit rather than an error:
// the pairs past it are dropped and the parse answers.
const many: string[] = [];
for (let i = 0; i < 1005; i++) {
  many.push("k" + i + "=v");
}
console.log(Object.keys(querystring.parse(many.join("&"))).length);

// `decode` and `encode` are the same two functions under node's older names.
console.log(querystring.decode("a=1").a, querystring.encode({ a: "1" }));
export {};
