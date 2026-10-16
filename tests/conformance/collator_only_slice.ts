// A program whose only `Intl` is comparing strings carries the collation data
// and none of what a formatter reads: no currency bundles, plural rules,
// numbering systems or supplemental tables. Two thousand strings over accents,
// case, digits, punctuation, ligatures, combining marks, CJK and emoji, under
// the options a collator takes and four locales, hashed against node.
const pool = ["a", "A", "b", "B", "z", "Z", "é", "É", "e", "ß", "ss", "æ", "Æ", "ø", "å", "ö", "ü", "ñ", "ç", "1", "2", "10", "9", " ", "-", "_", ".", "@", "/", "ﬁ", "́", "ǅ", "ı", "İ", "中", "文", "한", "ア", "😀", "ẞ", "x", "y"];
let seed = 12345;
function rnd(n: number): number { seed = (seed * 48271) % 2147483647; return seed % n; }
const words: string[] = [];
for (let i = 0; i < 2000; i++) {
  let w = "";
  const len = 1 + rnd(6);
  for (let j = 0; j < len; j++) w += pool[rnd(pool.length)];
  words.push(w);
}
let h = 0;
const mix = (r: number) => { h = (h * 31 + (r < 0 ? 1 : r > 0 ? 2 : 3)) % 1000000007; };
for (let i = 0; i + 1 < words.length; i++) mix(words[i]!.localeCompare(words[i + 1]!, "en"));
console.log("en", h);
const sorted = [...words].sort((a, b) => a.localeCompare(b, "en"));
console.log(sorted.slice(0, 20).join("|"), sorted.slice(-5).join("|"));
const collators: [string, Intl.Collator][] = [
  ["base", new Intl.Collator("en", { sensitivity: "base" })],
  ["accent", new Intl.Collator("en", { sensitivity: "accent" })],
  ["numeric", new Intl.Collator("en", { numeric: true })],
  ["upper", new Intl.Collator("en", { caseFirst: "upper" })],
  ["punct", new Intl.Collator("en", { ignorePunctuation: true })],
];
for (const [name, c] of collators) {
  h = 0;
  for (let i = 0; i + 1 < words.length; i++) mix(c.compare(words[i]!, words[i + 1]!));
  console.log(name, h);
}
for (const loc of ["de", "sv", "en-US", "fr", "zz", "en-u-kn-true", "de-u-co-phonebk", "zh-u-co-pinyin", "ja", "und", "en-GB", "nb"]) {
  h = 0;
  for (let i = 0; i + 1 < words.length; i++) mix(words[i]!.localeCompare(words[i + 1]!, loc));
  console.log(loc, h);
}
export {};
