// The ECMAScript 2026 members, against the runtimes that have them.
//
// `es/LEDGER.md` is the inventory and `NEXT-ES2027.md` is the brief; this is
// where the ones that are built are held to node's behaviour. Nothing here is
// printed with its message text: node and bun word the same `SyntaxError`
// differently, and the class is what the standard actually pins.
//
// `Math.sumPrecise` is missing from this file on purpose. node 26.8.1 does not
// have it, V8 not having shipped it, so a comparison against node would read
// as a divergence when it is node that is behind. It has a file of its own.

// `Error.isError` folds to a constant here, because the checker already knows
// what it was handed. node has to read a brand off the value, which is what
// makes it work there across realms and for an object whose prototype is
// `Error.prototype` and which is not an error; neither of those exists here,
// where every value has a type and an error is a class descending from
// `Error`. The answers agree, and this one costs nothing at run time.
class ParseFailure extends Error {}

console.log("isError  ", Error.isError(new Error("plain")));
console.log("subclass ", Error.isError(new ParseFailure("mine")));
console.log("number   ", Error.isError(5));
console.log("string   ", Error.isError("Error"));

// The base64 and hex pairs. `toBase64` and `toHex` answer a string, and their
// `from` halves answer a new array; the two `setFrom` members decode into an
// array the caller already has, which is what makes them bounded.
const bytes = new Uint8Array([1, 2, 3, 250]);
console.log("toHex    ", bytes.toHex());
console.log("toBase64 ", bytes.toBase64());
console.log("url      ", bytes.toBase64({ alphabet: "base64url" }));
console.log("unpadded ", bytes.toBase64({ omitPadding: true }));
console.log("fromHex  ", Uint8Array.fromHex("0102037a").join(","));
console.log("fromB64  ", Uint8Array.fromBase64("AQIDBAUG").join(","));

// A receiver larger than the input keeps its zeroes, and one smaller stops at
// its own end and says how far it got. Neither throws for being short.
function decode(size: number, run: (a: Uint8Array) => { read: number; written: number }): string {
  const a = new Uint8Array(size);
  try {
    const r = run(a);
    return `read ${r.read} wrote ${r.written} [${a.join(",")}]`;
  } catch (e) {
    return `${(e as Error).name} [${a.join(",")}]`;
  }
}

console.log("hex fits ", decode(4, (a) => a.setFromHex("01020304")));
console.log("hex over ", decode(3, (a) => a.setFromHex("0102030405")));
console.log("hex under", decode(6, (a) => a.setFromHex("0102")));
console.log("b64 fits ", decode(3, (a) => a.setFromBase64("AQID")));
console.log("b64 over ", decode(4, (a) => a.setFromBase64("AQIDBAUG")));
console.log("b64 url  ", decode(4, (a) => a.setFromBase64("-_-_", { alphabet: "base64url" })));
console.log("b64 pad  ", decode(4, (a) => a.setFromBase64("AQ==")));

// Where the two disagree about the order of the capacity test and the validity
// test, which is the specification's doing rather than this compiler's. `hex`
// checks capacity at the top of each pair, so it never looks at the `zz`;
// base64 checks it only once a four-character chunk completes, so it fills the
// receiver and then throws on the `!`.
console.log("hex stops", decode(3, (a) => a.setFromHex("010203zz")));
console.log("b64 reads", decode(3, (a) => a.setFromBase64("AQID!!!!")));

// An odd-length hex string is refused before anything is written, and an
// invalid pair after a valid one keeps what came before it. The difference is
// observable in the receiver.
console.log("hex odd  ", decode(4, (a) => a.setFromHex("010203040")));
console.log("hex bad  ", decode(4, (a) => a.setFromHex("01zz")));

// `lastChunkHandling`. A trailing group of one character carries no whole byte,
// so it is an error under `loose` and under `strict`, and under
// `stop-before-partial` it is exactly the partial chunk that mode exists to
// leave alone. That last case used to throw here.
for (const text of ["AQIDA", "AQIDAB", "AQIDABC"]) {
  const kept = Uint8Array.fromBase64(text, { lastChunkHandling: "stop-before-partial" });
  console.log("partial  ", text, kept.join(","));
}
console.log("loose    ", Uint8Array.fromBase64("AQIDAB").join(","));
console.log("set part ", decode(4, (a) => a.setFromBase64("AQIDA", { lastChunkHandling: "stop-before-partial" })));

// The upsert pair. Neither overwrites: a key already there answers what it
// holds, which is what separates these from `set`. `getOrInsertComputed` is
// the one that matters for cost, its callback running only where there was
// nothing to answer with.
const counts = new Map<string, number>();
console.log("insert   ", counts.getOrInsert("a", 1), counts.getOrInsert("a", 99), counts.size);

let built = 0;
function tally(k: string): number {
  built++;
  return k.length;
}
console.log("computed ", counts.getOrInsertComputed("bb", tally), built);
console.log("again    ", counts.getOrInsertComputed("bb", tally), built);
console.log("fresh    ", counts.getOrInsertComputed("ccc", tally), built);
console.log("entries  ", [...counts.entries()].map(([k, v]) => `${k}=${v}`).join(" "));

// The value is an ordinary argument, so it is built whether or not it is used.
// Only the callback is deferred, and it is deferred by being a function.
let made = 0;
function value(): number {
  made++;
  return 7;
}
counts.getOrInsert("a", value());
console.log("eager    ", made, counts.get("a"));

// The idiom the proposal is for: one lookup where the pair was two, and the
// empty array allocated only for a key that did not have one.
const grouped = new Map<string, string[]>();
for (const word of ["ant", "ape", "bee", "bat", "cow"]) {
  grouped.getOrInsertComputed(word[0] ?? "", () => []).push(word);
}
console.log("grouped  ", [...grouped.entries()].map(([k, v]) => `${k}:${v.join("/")}`).join(" "));

// `WeakMap` reaches the same two members, a weak table being a strong one
// here. A record key is compared by identity, which is what makes this work.
type Handle = { id: number };
const seen = new WeakMap<Handle, string>();
const handle: Handle = { id: 1 };
console.log("weak     ", seen.getOrInsert(handle, "first"), seen.getOrInsert(handle, "second"));
console.log("weak calc", seen.getOrInsertComputed({ id: 2 }, (k) => `made ${k.id}`));
