// `TextDecoder` and `TextEncoder`, which WinterTC's Minimum Common API
// requires and which are the only way a program here has to get between bytes
// and a string.
//
// Every line is one the Encoding Standard decides and the two engines agree
// on, which is what makes them worth pinning: the label table sends `latin1`
// to windows-1252 rather than to ISO-8859-1, a byte-order mark is stripped
// unless it is asked for, an invalid sequence becomes one U+FFFD per maximal
// subpart rather than one per byte, and `fatal` refuses what the default
// replaces.
const enc = new TextEncoder();
const dec = new TextDecoder();

console.log(enc.encoding, dec.encoding, dec.fatal, dec.ignoreBOM);

// Round trip, including a code point outside the basic plane: fifteen bytes
// and ten UTF-16 code units, which is the whole reason `.length` is not the
// byte count.
const round = enc.encode("héllo → 🌍");
console.log(round.length, dec.decode(round), dec.decode(round).length);

// One U+FFFD per maximal invalid subpart. `c0` is never a lead byte and `af`
// is then a stray continuation, so `a\xc0\xafb` is four code units and not
// three: the pair does not become one replacement between them.
const bad = new Uint8Array(4);
bad[0] = 0x61;
bad[1] = 0xc0;
bad[2] = 0xaf;
bad[3] = 0x62;
const broken = dec.decode(bad);
console.log(broken.length, broken === "a��b");

// A byte-order mark belongs to the encoding rather than to the text, so it
// goes; `ignoreBOM` is what keeps it, and then it is one code unit of its own.
const bom = new Uint8Array(6);
bom[0] = 0xef;
bom[1] = 0xbb;
bom[2] = 0xbf;
bom[3] = 0x68;
bom[4] = 0x69;
bom[5] = 0x21;
console.log(dec.decode(bom), new TextDecoder("utf-8", { ignoreBOM: true }).decode(bom).length);

// The standard sends `latin1`, `iso-8859-1` and `ascii` all to windows-1252,
// which surprises people and is deliberate: 0x80 is the euro sign there and a
// decoder answering a C1 control character would disagree with every browser.
const cp1252 = new TextDecoder("latin1");
const two = new Uint8Array(2);
two[0] = 0x80;
two[1] = 0xa9;
console.log(cp1252.encoding, cp1252.decode(two));

// UTF-16, where a surrogate pair is one code point and two code units.
const utf16 = new TextDecoder("utf-16le");
const pair = new Uint8Array(4);
pair[0] = 0x3d;
pair[1] = 0xd8;
pair[2] = 0x0d;
pair[3] = 0xde;
console.log(utf16.encoding, utf16.decode(pair), utf16.decode(pair).length);

// A lead surrogate with nothing after it is not a code point, so it is
// replaced exactly as a broken UTF-8 sequence is.
const lone = new Uint8Array(2);
lone[0] = 0x3d;
lone[1] = 0xd8;
console.log(utf16.decode(lone) === "�");

// `fatal` refuses what the default replaces, and the message is node's.
try {
  new TextDecoder("utf-8", { fatal: true }).decode(bad);
  console.log("fatal: accepted");
} catch (e) {
  console.log("fatal:", (e as Error).message);
}

// An empty decode is the empty string rather than an error.
console.log(dec.decode(new Uint8Array(0)) === "", enc.encode("").length);

export {};
