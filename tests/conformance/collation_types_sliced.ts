// Every collation type the root bundle carries, read out of a slice whose
// root bundle has had its rules text taken out and everything after it moved
// down: the emoji and eor tables, the search table, phonebook and unihan.
const words = ["😀", "😃", "a", "B", "é", "e", "ä", "Æ", "中", "文", "汉", "字", "ß", "ss", "z", "1", "10", "2", "👍", "🙂", "ǆ"];
const e1 = new Intl.Collator("en-u-co-emoji");
const e2 = new Intl.Collator("en-u-co-eor");
const e3 = new Intl.Collator("de-u-co-phonebk");
const e4 = new Intl.Collator("zh-u-co-unihan");
const e5 = new Intl.Collator("en");
console.log([...words].sort((a, b) => e1.compare(a, b)).join(" "));
console.log([...words].sort((a, b) => e2.compare(a, b)).join(" "));
console.log([...words].sort((a, b) => e3.compare(a, b)).join(" "));
console.log([...words].sort((a, b) => e4.compare(a, b)).join(" "));
console.log([...words].sort((a, b) => e5.compare(a, b)).join(" "));
const s = new Intl.Collator("en", { usage: "search", sensitivity: "base" });
console.log(["a", "á", "A", "b"].map((x) => s.compare(x, "a")).join(","));
