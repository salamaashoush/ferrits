// irreconcilable: no flag reproduces the JavaScript answer here.
//
// Documents the one place the string representation diverges from JavaScript.
// A JavaScript string is a sequence of UTF-16 code units, and half of a
// surrogate pair is a value one can hold on its own: `"😀".slice(1)` is a
// string of length one holding U+DE00 and nothing else. Strings here are
// UTF-8, which has no spelling for a lone surrogate at all.
//
// So an index that lands inside an astral code point has nowhere to go. This
// runtime keeps the code point whole where it can and answers the empty string
// where it cannot, and JavaScript answers the half. It is the same trade the
// array representation makes: a dense payload has no bit pattern spare for a
// hole, and UTF-8 has none spare for half a pair.
//
// Everything below the basic plane is exact, which is what text in every
// script actually is. `tests/conformance/unicode.ts` is that half, and
// `isWellFormed` answering true always is this one seen from the other side:
// a string that cannot hold a lone surrogate cannot hold a malformed one.

const emoji = "😀";
console.log("length      :", emoji.length);
console.log("slice(1)    :", emoji.slice(1).length);
console.log("charAt(0)   :", emoji.charAt(0).length);
console.log("charAt(1)   :", emoji.charAt(1).length);
console.log("charCodeAt0 :", emoji.charCodeAt(0));
console.log("charCodeAt1 :", emoji.charCodeAt(1));

// Whole code points are exact, which is the case a program actually writes.
const mixed = "aé中😀z";
console.log("whole       :", mixed.length, mixed.toUpperCase(), mixed.indexOf("中"));

// The same trade seen from a decoder rather than from an index. A UTF-16
// stream may end on a lead surrogate whose trail never arrives, and node hands
// that half back as a string of length one; there is no such string here, so
// what comes out is the replacement character. Everything before the split is
// exact, which is the line above it.
import { StringDecoder } from "string_decoder";
const half = new StringDecoder("utf16le");
let bytes = "";
for (const b of [0x41, 0x00, 0x3d, 0xd8]) {
  bytes += String.fromCharCode(b);
}
const decoded = half.write(Buffer.from(bytes, "latin1")) + half.end();
console.log("utf16 end   :", decoded.length, decoded.charCodeAt(decoded.length - 1));

// A pattern without `u` reads a pair as two units, and one that matches a
// single unit matches half of it in JavaScript. Here the half has no spelling,
// so the match takes the pair whole: one replacement where node makes two.
console.log("replace     :", "a😀b".replace(/[^ab]/g, "_"));
