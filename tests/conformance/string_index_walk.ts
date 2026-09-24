// Indexing a string that is not ASCII in order, forwards and backwards, which
// used to walk its bytes from the start at every index. A binary string out
// of `atob` and a charCodeAt loop over it, the shape every base64 decoder has,
// took quadratic time: a few hundred kilobytes of audio never finished.

const bytes = new Uint8Array(1 << 20);
for (let i = 0; i < bytes.length; i++) bytes[i] = (i * 7919 + (i >> 9)) & 0xff;
const chars: string[] = [];
for (const b of bytes) chars.push(String.fromCharCode(b));
const text = atob(btoa(chars.join("")));

let forward = 0;
for (let i = 0; i < text.length; i++) forward = (forward * 31 + text.charCodeAt(i)) >>> 0;
let backward = 0;
for (let i = text.length - 1; i >= 0; i--) backward = (backward * 31 + text.charCodeAt(i)) >>> 0;
let pieces = 0;
for (let i = 0; i < text.length; i += 1021) pieces = (pieces * 31 + text.slice(i, i + 3).charCodeAt(2)) >>> 0;
console.log(text.length, forward, backward, pieces);

// Astral code points, two units each, read unit by unit and point by point.
let astral = "";
for (let i = 0; i < 50000; i++) astral += i % 3 ? "é" : "\u{1F600}";
let units = 0, points = 0;
for (let i = 0; i < astral.length; i++) {
  units = (units * 33 + astral.charCodeAt(i)) >>> 0;
  points = (points * 33 + (astral.codePointAt(i) ?? 0)) >>> 0;
}
console.log(astral.length, units, points, astral.charAt(astral.length - 4), astral.at(-1));
