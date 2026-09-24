// Two of CLDR's numbering systems have digits outside the Basic Multilingual
// Plane: Chakma's zero is U+1D136 and Adlam's is U+1E950, so each digit is a
// surrogate pair in UTF-16 and four bytes in UTF-8. Every other place a digit
// is substituted, the pair stays whole.
//
// The exponent is not. ICU writes the two-digit exponent 21 as the *high*
// surrogate of the first digit, then the second digit whole, then the *low*
// surrogate of the first: two lone halves and a digit between them. Node hands
// that string over as ICU wrote it, and so does this: a lone surrogate is the
// three bytes WTF-8 gives it, so `charCodeAt` reads the same units node does,
// and printing writes each half as U+FFFD as node's output does.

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
