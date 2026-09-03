// tsc-diverges: TS2339
// tsc-diverges: TS2304
//
// tsc 7.0.2 has neither member in any library it ships, and no `RawJSON` type
// to name in an annotation, so both read as missing there. Both engines have
// them, which is what this file is compared against.
// `JSON.rawJSON` and `JSON.isRawJSON`, which are ES2026's JSON source text
// access.
//
// What `rawJSON` answers is text `stringify` writes out as it stands, which is
// how a program round-trips a number too large for a double without losing
// digits: reading `12345678901234567890` as a `number` and writing it back
// gives `12345678901234600000`, and this never reads it as one.
//
// The brand is `Ty::RawJson` and nothing at run time. The specification puts a
// hidden slot on an object so that `stringify` can tell one from an ordinary
// object with a `rawJSON` property; here the type says it, so the value is the
// string and the distinction costs nothing. Everything a program can see is
// the same either way, which is what the lines below are.

const big = JSON.rawJSON("12345678901234567890");
console.log("held   ", JSON.stringify(big));
console.log("lost   ", JSON.stringify(Number("12345678901234567890")));
console.log("brand  ", JSON.isRawJSON(big), JSON.isRawJSON("12"), JSON.isRawJSON(5));
console.log("typeof ", typeof big);

// In every position a value can be in.
console.log("field  ", JSON.stringify({ id: big, name: "x" }));
console.log("nested ", JSON.stringify({ list: [1, 2], raw: JSON.rawJSON("1e400") }));
// A tuple where the positions differ, which is what an array literal holding
// two types is here: one element type is what an array has.
const mixed: [RawJSON, RawJSON, number] = [big, JSON.rawJSON("null"), 3];
console.log("element", JSON.stringify(mixed));
console.log("indent ", JSON.stringify({ a: big }, null, 2));

// Every primitive the standard allows, and nothing around it.
console.log("kinds  ", JSON.stringify([
  JSON.rawJSON("true"),
  JSON.rawJSON("false"),
  JSON.rawJSON("null"),
  JSON.rawJSON("-1.5e-3"),
  JSON.rawJSON("\"text\""),
]));

// An object, an array, whitespace and a number the grammar does not admit are
// each a `SyntaxError` naming itself. That is the member's own rule rather
// than a narrowing of what the reader takes.
function refused(text: string): string {
  try {
    JSON.rawJSON(text);
    return "took it";
  } catch (e) {
    return e instanceof Error ? e.name : "?";
  }
}
console.log("object ", refused("{}"));
console.log("array  ", refused("[1]"));
console.log("space  ", refused(" 1"));
console.log("zeros  ", refused("01"));
console.log("empty  ", refused(""));
console.log("word   ", refused("undefined"));

// A value that crossed a boundary is the one shape the brand cannot be folded
// for, so the box it went into carries the answer.
const crossed: unknown = big;
console.log("crossed", JSON.isRawJSON(crossed), JSON.isRawJSON(JSON.parse("1")));
