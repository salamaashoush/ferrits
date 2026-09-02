// `unknown` as what a value that crossed a boundary can be: an array or a
// record goes into one whatever its elements are, and a union carrying one
// goes in as a change of tag rather than a walk.
//
// The comparisons are the point rather than the widening. A tagged value
// compared with one of its members is that member's own equality: two strings
// by their contents, two numbers by their doubles, and an object by the
// identity a pointer already carries. Comparing the words instead answered
// false for two equal strings built separately, and refused to assemble at all
// against a boolean, which is the shape of thing a tagged representation gets
// wrong without saying so.
function describe(v: unknown): string {
  if (v === undefined) {
    return "absent";
  }
  if (v === null) {
    return "null";
  }
  if (v === false) {
    return "off";
  }
  if (v === true) {
    return "on";
  }
  if (v === "help") {
    return "the help word";
  }
  if (v === 42) {
    return "the answer";
  }
  if (typeof v === "string") {
    return "string:" + v;
  }
  if (typeof v === "number") {
    return "number:" + v;
  }
  if (Array.isArray(v)) {
    return "array";
  }
  return "object";
}

const words: string[] = ["alpha", "beta"];
const counts: Record<string, number> = { a: 1, b: 2 };
const flags: boolean[] = [true, false];
const nested: string[][] = [["x"], ["y", "z"]];
const mixed: string | number | boolean | string[] = ["only"];
const single: string | number | boolean | string[] = "just a word";

console.log(describe(undefined));
console.log(describe(null));
console.log(describe(false));
console.log(describe(true));
console.log(describe(42));
console.log(describe(7.5));
console.log(describe("beta"));
console.log(describe(words));
console.log(describe(counts));
console.log(describe(flags));
console.log(describe(nested));
console.log(describe(mixed));
console.log(describe(single));

// A string the program built rather than wrote. Nothing interned it, so the
// pointer is not the literal's and only its bytes can answer the comparison.
const half = "lp";
const built: unknown = "he" + half;
console.log(describe(built));

// The count of an argument that never lands in one, which is the digits the
// tag has to leave alone.
const wide: unknown = 9007199254740993;
console.log(describe(wide));

// Widening keeps the value: the tag rides in bits the pointer never used, so
// what comes back is the object that went in.
const same: unknown = words;
console.log(same === words, same === counts, same === flags);

// A union whose members have no layout in common becomes an `unknown` by
// renumbering its tags, so the array member arrives as an array.
const many: (string | number | boolean | string[])[] = [
  "one",
  2,
  true,
  ["three"],
];
for (const m of many) {
  const u: unknown = m;
  console.log(describe(u));
}

// Whether a tagged value is true is the question its member answers, not
// whether the word is there. Testing the word made `false`, `0` and the empty
// string all truthy, which is the answer JavaScript gives for none of them.
const falsy: (string | number | boolean)[] = ["", "a", 0, 1, false, true];
for (const f of falsy) {
  console.log(f ? "truthy" : "falsy");
}
const each: unknown[] = ["", "a", 0, 1, false, true, null, words, counts];
for (const e of each) {
  console.log(e ? "truthy" : "falsy");
}

// `NaN` is falsy, and it is the one number that is not equal to zero and is
// not there either: an unordered compare answers that it is.
const notANumber = Number("nope");
console.log(notANumber ? "truthy" : "falsy", (0 / 0) ? "truthy" : "falsy");

// A typed array crosses as a described box, and used to be refused beside an
// array and a record. The reason for excluding those two does not apply to it:
// they have tags of their own, so a `Date[]` under the box would answer
// `Array.isArray` false where node answers true, and `Array.isArray` of a typed
// array is false in node already, which is exactly what the box answers.
const bytes: unknown = new Uint8Array([1, 2, 3]);
const buffered: unknown = Buffer.from("hi");
console.log(typeof bytes, Array.isArray(bytes), bytes instanceof Uint8Array);
console.log(typeof buffered, buffered instanceof Uint8Array);
if (bytes instanceof Uint8Array) {
  console.log(bytes.length, bytes[0], bytes[2]);
}

// And `object`, which is that cell without its primitives, so the same box is
// where one goes.
const asObject: object = new Uint8Array([7]);
console.log(typeof asObject, Array.isArray(asObject));
if (asObject instanceof Uint8Array) {
  console.log(asObject.length, asObject[0]);
}
