// The ES2026 base64 and hex pairs, which are bytes to text and back.
//
// Not the pair `btoa` and `atob` are, which `base64_uri.ts` covers: those take
// a string whose code units are octets and follow the Infra standard's
// forgiving-base64, and these take bytes, name their alphabet, and refuse with
// a `SyntaxError` where the other pair throws an `InvalidCharacterError`.
// Neither the input, the output, the alphabet nor the error is shared, so
// neither is the code.
//
// tsc-diverges: TS2339
// tsc-diverges: TS2550
//
// `conformance.sh` pins `--lib es2025`, and these are an ES2026 proposal:
// TypeScript has them under `--lib esnext` and not under the newest numbered
// one, and it reports the instance half and the static half under different
// codes. Both engines ship them, which is what decides whether they belong
// here. Both declarations come off when a numbered lib has them, and a code
// that stops firing fails this gate too, so neither can rot into a blanket
// suppression.
//
// They are `Uint8Array`'s and not every width's, which is why the surface has
// a prototype chain at all: `%TypedArray%.prototype` has none of these, so
// `new Float64Array(2).toHex()` has to be the error tsc says it is.

const a = new Uint8Array(4);
a[0] = 1;
a[1] = 2;
a[2] = 3;
a[3] = 250;

console.log("hex     ", a.toHex());
console.log("base64  ", a.toBase64());

// The two options are independent: `base64url` still pads unless the padding
// is asked off, and dropping the padding is not the same as changing the
// alphabet.
console.log("nopad   ", a.toBase64({ omitPadding: true }));
console.log("url     ", a.toBase64({ alphabet: "base64url" }));
console.log("urlnopad", a.toBase64({ alphabet: "base64url", omitPadding: true }));

console.log("fromHex ", [...Uint8Array.fromHex("010203fa")].join(","));
console.log("fromB64 ", [...Uint8Array.fromBase64("AQID+g==")].join(","));
console.log("fromUrl ", [...Uint8Array.fromBase64("AQID-g", { alphabet: "base64url" })].join(","));

// Round trips, including the empty one, where the length arithmetic has an
// off-by-one at every edge.
const empty = new Uint8Array(0);
console.log("empty   ", JSON.stringify(empty.toHex()), JSON.stringify(empty.toBase64()));
for (let n = 1; n <= 5; n++) {
  const b = new Uint8Array(n);
  for (let i = 0; i < n; i++) b[i] = i * 51;
  const back = Uint8Array.fromBase64(b.toBase64());
  const backHex = Uint8Array.fromHex(b.toHex());
  console.log("trip    ", n, b.toBase64(), b.toHex(), back.length, backHex.length);
}

// Whitespace is skipped by the base64 decode and not by the hex one, which is
// the one place the two disagree about their input rather than their alphabet.
console.log("spaced  ", [...Uint8Array.fromBase64("AQ ID+g==")].join(","));

// A group that is not four characters long. `loose` takes what it can, and the
// other two handlings are why the option exists.
console.log("partial ", [...Uint8Array.fromBase64("AQI")].join(","));
console.log("stop    ", [...Uint8Array.fromBase64("AQIDAQI", { lastChunkHandling: "stop-before-partial" })].join(","));
try {
  Uint8Array.fromBase64("AQI", { lastChunkHandling: "strict" });
  console.log("strict  ", "no throw");
} catch {
  console.log("strict  ", "threw");
}

// Everything the decodes refuse. A one-character group carries no whole byte,
// padding has to complete the group it is in, and a character outside the
// alphabet is not whitespace to be skipped.
for (const bad of ["A", "AQID=", "!!", "AQ==ID"]) {
  try {
    Uint8Array.fromBase64(bad);
    console.log("bad b64 ", JSON.stringify(bad), "no throw");
  } catch {
    console.log("bad b64 ", JSON.stringify(bad), "threw");
  }
}
for (const bad of ["0", "0g", "zz", " 00"]) {
  try {
    Uint8Array.fromHex(bad);
    console.log("bad hex ", JSON.stringify(bad), "no throw");
  } catch {
    console.log("bad hex ", JSON.stringify(bad), "threw");
  }
}
// Case is read either way and written one way.
console.log("case    ", [...Uint8Array.fromHex("0A0b")].join(","), new Uint8Array(1).fill(171).toHex());
