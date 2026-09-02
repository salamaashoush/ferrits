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

// `{ stream: true }` keeps an incomplete sequence for the next chunk, which is
// the whole difference between decoding a file and decoding a socket: three
// bytes of a code point split across two reads is one character rather than
// four replacements. The option is read off the literal at the call, exactly
// as the constructor's two are, so a misspelling is an error naming it.
const chunked = new TextDecoder();
const head = new Uint8Array(2);
head[0] = 0xe2;
head[1] = 0x82;
const tail = new Uint8Array(2);
tail[0] = 0xac;
tail[1] = 0x41;
const first = chunked.decode(head, { stream: true });
const second = chunked.decode(tail, { stream: true });
console.log("held back:", first === "", "then:", second);

// The last call is not streaming, and what it does with a sequence that never
// completed is what the end of a stream means.
console.log("unfinished:", chunked.decode(head, { stream: true }) === "",
            chunked.decode() === "\uFFFD");

// `encodeInto`, which is the same encode into a buffer the caller owns.
//
// `read` counts UTF-16 code units and `written` counts bytes, so an astral
// code point reads two and writes four. A code point that does not fit whole
// is not written at all, which is what stops a destination ever holding half a
// character.
function into(s: string, n: number): string {
  const room = new Uint8Array(n);
  const moved = new TextEncoder().encodeInto(s, room);
  const bytes: string[] = [];
  for (let i = 0; i < room.length; i++) {
    bytes.push(String(room[i]));
  }
  return moved.read + "/" + moved.written + " [" + bytes.join(",") + "]";
}
console.log("fits:", into("hello", 8));
console.log("cut short:", into("hello", 3));
console.log("multibyte:", into("h\u00e9llo", 4));
console.log("one that just fits:", into("\u00e9", 2));
console.log("one that does not:", into("\u00e9", 1));
console.log("surrogate pair:", into("\u{1f600}", 4));
console.log("pair with no room:", into("\u{1f600}", 3));
console.log("nothing either side:", into("", 0));

export {};
