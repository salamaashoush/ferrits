// irreconcilable: node writes invalid UTF-16 here and this runtime's strings
// cannot hold one.
//
// Two of CLDR's numbering systems have digits outside the Basic Multilingual
// Plane: Chakma's zero is U+1D136 and Adlam's is U+1E950, so each digit is a
// surrogate pair in UTF-16 and four bytes in UTF-8. Every other place a digit
// is substituted, node handles them: the mantissa below is right in both
// engines and so is every grouped integer.
//
// The exponent is not. Node writes the two-digit exponent 21 as the *high*
// surrogate of the first digit, then the second digit whole, then the *low*
// surrogate of the first: `\ud804` `𑄸` `\udd37`. Two lone surrogates and a
// digit in the wrong place. ICU produces the same units, this being the same
// ICU, so what is written here is what node writes.
//
// **The printed bytes agree.** Both engines encode those units as UTF-8 with
// the unpaired halves replaced, so `console.log` of one of these is identical
// in both and the differential sweeps count no difference at all: 8,051,109
// formatted values over every locale, every currency and every notation.
//
// What differs is `charCodeAt`, and it differs for a reason that has nothing
// to do with `Intl`: a string here is UTF-8 and cannot carry an unpaired
// surrogate, so `String.fromCharCode(0xd804)` is U+FFFD too. That is the whole
// of the divergence below, and it is the string representation's rather than
// the locale data's.

const codes = (s: string): string => {
  let out = "";
  for (let i = 0; i < s.length; i++) {
    out += (out === "" ? "" : " ") + s.charCodeAt(i).toString(16);
  }
  return out;
};

for (const tag of ["ccp", "ff-Adlm"]) {
  const sci = new Intl.NumberFormat(tag, { notation: "scientific" });
  console.log(tag, "scientific", codes(sci.format(1e21)));
  const eng = new Intl.NumberFormat(tag, { notation: "engineering" });
  console.log(tag, "engineering", codes(eng.format(-1234567890123)));
  // The mantissa and the grouped integer, which both engines agree about.
  const plain = new Intl.NumberFormat(tag);
  console.log(tag, "plain", plain.format(1234567890));
}

export {};
