// bun-diverges: JavaScriptCore writes its own messages for these two
// failures. `URI malformed` is `URI error` there, and both of `atob`'s become
// `The string contains invalid characters.`, which loses the distinction node
// draws between a character outside the alphabet and a length that cannot be
// an encoding. node is the reference the contract names, so the messages here
// are node's.
//
// The four URI escapes and the two base64 functions, which are the six free
// functions a program reaches for when text has to cross a wire.
//
// The pairs are pinned together on purpose. `encodeURI` and `decodeURI` share
// one table of reserved characters read from both ends, and a change to either
// half that the other did not see shows up here as a round trip that stopped
// closing rather than as a wrong answer somewhere downstream.

// The unescaped set is what neither encoder touches.
console.log(encodeURIComponent("aA0-_.!~*'()"));

// The reserved characters are structure to `encodeURI` and text to
// `encodeURIComponent`, which is the whole difference between them: escaping a
// `/` would change which path a URI names.
console.log(encodeURIComponent(";/?:@&=+$,#"));
console.log(encodeURI(";/?:@&=+$,#"));
console.log(encodeURI("a b/c?d"), encodeURIComponent("a b/c?d"));

// Everything else is the UTF-8 of the code point, one escape per byte, so a
// character outside the basic plane is four of them.
console.log(encodeURIComponent("héllo → 🌍"));
console.log(encodeURIComponent(String.fromCodePoint(0x10ffff)));
console.log(encodeURI("a[b]c|d^e`f{g}h"));

// Decoding is the same table read backwards, and `decodeURI` leaves a reserved
// escape exactly as it was written: the case of the hex it never decoded is
// preserved too.
console.log(decodeURIComponent("h%C3%A9llo%20%E2%86%92%20%F0%9F%8C%8D"));
console.log(decodeURI("a%20b%2Fc%3Fd%23e"), decodeURI("a%2fb"));
console.log(decodeURIComponent("%c3%a9"), decodeURIComponent("%C3%a9"));

// `%25` is the one escape both decoders decode, because a percent sign is not
// structure. So `decodeURI` is not idempotent and is not meant to be.
console.log(decodeURI("%25"), decodeURI("%2525"), encodeURI("100%"));

// A round trip, which is what the shared table buys.
const url = "https://example.com/a b?q=1&r=2#top";
console.log(decodeURI(encodeURI(url)) === url);
console.log(decodeURIComponent(encodeURIComponent(url)) === url);

// The decoder is strict where a `TextDecoder` is forgiving: an overlong form,
// a surrogate written as bytes and anything above U+10FFFF are all refused
// rather than replaced, and so is an escape that runs off the end.
for (const bad of ["%", "%2", "%ZZ", "%80", "%C0%AF", "%E0%80%80", "%ED%A0%80",
                   "%F4%90%80%80", "%E2%86", "%C3z"]) {
  try {
    console.log("decoded", decodeURIComponent(bad));
  } catch (e) {
    console.log("uri", JSON.stringify(bad), (e as Error).message);
  }
}

// `btoa` takes octets wearing a string, so U+00FF is a byte and U+0100 is not.
console.log(btoa("hello"), btoa("hi"), btoa("h"), JSON.stringify(btoa("")));
console.log(btoa("ÿþ"), btoa(String.fromCharCode(0, 1, 2)));

// `atob` gives them back, one code unit per octet whatever it took to spell.
console.log(atob("aGVsbG8="), atob("aGVsbG9"), atob("//4=").length);
console.log(atob("//4=").charCodeAt(0), atob("//4=").charCodeAt(1));

// Padding may be absent, and ASCII whitespace is ignored. A vertical tab is
// not ASCII whitespace here, though `String.prototype.trim` treats it as
// whitespace, which is a difference between two standards and not a bug.
console.log(atob(" aG\tVs\nbG8= "), JSON.stringify(atob("")));

// The two failures node reports differently, and the order of the checks that
// decides which: a character outside the alphabet outranks a length that
// cannot work, so five characters can be either.
for (const bad of ["a", "abcde", "Uno!F", "ab=", "abcd=", "=", "==", "a===",
                   "aG8=aG8=", "a-b_", "aGVsbG8=="]) {
  try {
    console.log("decoded", JSON.stringify(atob(bad)));
  } catch (e) {
    console.log("atob", JSON.stringify(bad), (e as Error).message);
  }
}
try {
  console.log(btoa("Ā"));
} catch (e) {
  console.log("btoa", (e as Error).message);
}

// A round trip over every octet, which is the property the two halves have to
// agree on and the one a table typo breaks.
let all = "";
for (let i = 0; i < 256; i++) all += String.fromCharCode(i);
console.log(atob(btoa(all)) === all, btoa(all).length);
