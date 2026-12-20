// The `String` and `Number` surfaces, against node.
//
// bun-diverges: JavaScriptCore's radix conversion differs from V8's for a
// value that needs more digits than a double carries, so `(1e21).toString(36)`
// is "5v1j4f4ds7c000" here and in node and "5v1j4f4ds79m9s" in bun. node is
// the reference the contract names, so what this file pins is node.
//
// Both were partly declared and partly hand-written somewhere else, which is
// how a member ends up existing twice and agreeing once. `Number` had its
// statics checked by a list in `infer.rs` and lowered by a match in
// `crates/ferrits/build.rs`, with neither in the table; `String` had eight members the table
// never mentioned and five that dropped the position argument the standard
// gives them, so `"abcabc".lastIndexOf("b", 2)` was not a call anyone could
// write.
//
// The formatting is the other half. `toFixed` scaled by a power of ten and
// looked for a half, and `1.45 * 10` is 14.5 exactly though 1.45 is
// 1.44999999999999995559: it answered "1.5" where node answers "1.4". It also
// wrote twenty-four digits for `(1e21).toFixed(3)`, which the standard says is
// "1e+21", and kept the sign on `(-0).toFixed(1)`. `toExponential` rounds its
// tie the same way and had the same bug.
const s = "Hello, World";

// `at` answers `string | undefined`, so these are logged rather than
// concatenated: that is the difference from `charAt` the type carries.
console.log(s.at(0));
console.log(s.at(-1));
console.log(s.at(99));
console.log(s.at(-99));
console.log(s.charAt(4) + "|" + s.charAt(99) + "|" + s.charCodeAt(1));
console.log(s.indexOf("o") + "|" + s.indexOf("o", 5) + "|" + s.lastIndexOf("o") + "|" + s.lastIndexOf("o", 5));
console.log(s.includes("World") + "|" + s.includes("Hello", 3) + "|" + s.startsWith("World", 7) + "|" + s.endsWith("Hello", 5));
console.log(s.slice(7) + "|" + s.substring(0, 5) + "|" + s.substr(7, 3) + "|" + s.substr(-5, 2));
console.log(s.toUpperCase() + "|" + s.toLowerCase() + "|" + s.toLocaleUpperCase() + "|" + s.toLocaleLowerCase());
console.log(s.replace("l", "L") + "|" + s.replaceAll("l", "L") + "|" + s.repeat(2).length);
console.log(s.padStart(15, "*") + "|" + s.padEnd(15, "*") + "|" + "  x  ".trim() + "|" + "  x  ".trimStart() + "|" + "  x  ".trimEnd());
// Annex B's names for the same two, which every engine has and which a program
// written before ES2019 uses. One helper and the same flags as the pair above,
// so they cannot come to disagree about what whitespace is.
console.log(`[${"  x  ".trimLeft()}]`, `[${"  x  ".trimRight()}]`);
console.log(s.valueOf() + "|" + s.toString() + "|" + s.isWellFormed() + "|" + s.toWellFormed());
console.log(s.split(", ").length + "|" + s.split("").length + "|" + s.split("l", 2).length + "|" + s.split("l", 0).length);
console.log(s.concat("!") + "|" + s.localeCompare("Hello") + "|" + s.length);

console.log(String.fromCharCode(72, 105) + "|" + String.fromCharCode(0x263A) + "|" + String.fromCharCode(0xD83D, 0xDE00));
console.log(String.fromCodePoint(72, 0x1F600, 0x263A));

// The values a loop over ordinary text never reaches.
// Every code point here is one this representation holds whole. Slicing into
// an astral pair is the one place UTF-8 and UTF-16 cannot agree, and
// `tests/divergent/surrogates.ts` is where that is written down.
const many = ["", "a", "é", "中文", "abécd", "日本語テキスト"];
for (const t of many) {
  console.log(t.length + "|" + t.toUpperCase() + "|" + t.slice(1) + "|" + t.charCodeAt(0));
  console.log(t.at(0));
  console.log(t.at(-1));
  console.log(t.padStart(6, "-") + "|" + t.repeat(2) + "|" + t.split("").length + "|" + t.isWellFormed());
}

const nums: number[] = [0, -0, 1, -1, 2.5, -2.5, 0.5, 1.005, 1.45, 0.1, 1 / 3,
  123.456, 1e21, 1e-7, 5e-324, 1.7976931348623157e308, 99999.99999, 1e15, 7.25];
for (const x of nums) {
  console.log(x.toFixed(0) + "|" + x.toFixed(1) + "|" + x.toFixed(3) + "|" + x.toFixed(17));
  console.log(x.toExponential() + "|" + x.toExponential(0) + "|" + x.toExponential(2) + "|" + x.toExponential(10));
  console.log(x.toPrecision() + "|" + x.toPrecision(1) + "|" + x.toPrecision(5) + "|" + x.toPrecision(17));
  console.log(x.toString() + "|" + x.toString(2) + "|" + x.toString(16) + "|" + x.toString(36));
  console.log(x.valueOf() + "|" + String(x));
}

console.log(Number.EPSILON + "|" + Number.MAX_SAFE_INTEGER + "|" + Number.MIN_SAFE_INTEGER);
console.log(Number.MAX_VALUE + "|" + Number.MIN_VALUE + "|" + Number.POSITIVE_INFINITY + "|" + Number.NEGATIVE_INFINITY);
console.log(Number.isInteger(1) + "|" + Number.isInteger(1.5) + "|" + Number.isFinite(1) + "|" + Number.isNaN(Number.NaN));
console.log(Number.isSafeInteger(9007199254740991) + "|" + Number.isSafeInteger(9007199254740993));
console.log(Number.parseFloat("1.5x") + "|" + Number.parseInt("42px") + "|" + Number.parseInt("0x1f"));

// `Number(x)` is a conversion per shape the way `String(x)` is, and it used to
// take a string and nothing else: `Number(10n)` is `10` in node and in `tsc`'s
// types and was a type error here. A boolean is the branch rather than a
// widening, one machine bit and a double having no representation in common.
console.log(Number("42") + "|" + Number(" 7 ") + "|" + Number("") + "|" + Number("x"));
console.log(Number(42) + "|" + Number(4.5) + "|" + Number(-0));
console.log(Number(10n) + "|" + Number(-3n) + "|" + Number(12345678901234567890n));
console.log(Number(true) + "|" + Number(false));
console.log(Number(null) + "|" + Number(undefined));
