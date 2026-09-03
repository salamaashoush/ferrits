// irreconcilable: node writes invalid UTF-16 here and there is no flag for it.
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
// digit in the wrong place, which is not a string any consumer can do
// anything with. This compiler writes `𑄷𑄸`.
//
// So this is not a divergence to reproduce. Matching it would mean emitting
// invalid UTF-16 on purpose, and the contract's reason for tracking node's
// output is that a program can see the difference; nothing can see this one
// except as mojibake. It is here so that the sixteen lines it accounts for in
// the differential sweep are accounted for by name.
//
// Everything else about these locales agrees: 163,764 of 163,780 formatted
// values over all 862 locales, and these sixteen.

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
