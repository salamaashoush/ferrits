// `String.prototype.normalize`, which is ICU's normaliser under the four names
// the standard gives it.
//
// In `runtime/intl.c` because that is the file that has ICU, and the one
// surface here that is not an `Intl` one: NFC and NFD are compiled into the
// library and NFKC and NFKD are a table in the data package, so a program that
// only normalises carries `nfkc.nrm` and no locale's bundle at all, and one
// that only ever writes NFC or NFD carries no data.
const s = "héllo";
console.log(s.length, s.normalize("NFD").length, s.normalize("NFC").length, s.normalize().length);
console.log("é".normalize("NFC") === "é", "é".normalize("NFD").length);

// The compatibility forms, which are the pair the data package carries.
console.log("ﬁ".normalize("NFKC"), "①".normalize("NFKD"), "²".normalize("NFKC"));

// Round trips, and the two edges.
const decomposed = s.normalize("NFD");
console.log(decomposed.normalize("NFC") === s, "".normalize("NFC").length, "abc".normalize("NFC"));

// A form the call does not write, which is asked as the program runs.
for (const form of ["NFC", "NFD", "NFKC", "NFKD"]) console.log(form, "ﬁé".normalize(form).length);

// A form outside the four is the `RangeError` node throws.
try {
  "x".normalize("XX");
} catch (e) {
  console.log((e as Error).name);
}
