// `formatToParts`, which is the same format split into the pieces node names.
//
// **The fields nest.** ICU reports a number's integer field as the whole of
// `1,234,567` and the group separators as fields inside it, where node writes
// five parts and gives the pieces of the outer field the outer field's name.
// So a part is the innermost field covering a position, a run of one owner is
// one part, and what no field covers is a `literal`: an Arabic negative opens
// with U+061C, which belongs to no field and is a literal in every engine.
//
// Three of the number names are the value's rather than the field's. A sign is
// a `minusSign` or a `plusSign` by what was formatted and not by what was
// written, which is what makes `signDisplay: "always"` of NaN a plus, and the
// integer field is where `NaN` and `∞` land under names of their own.
//
// `Intl.RelativeTimeFormat.prototype.formatToParts` is the one not built, and
// it is node's shape rather than ICU that stops it: a numeric part carries a
// third key naming the unit and a literal part does not, so node's array holds
// two object shapes where an array here holds one type.

const values: number[] = [0, 1, -1, 1234.5, -1234567.891, 0.000123, 1234567,
  999999.999, 1e21, NaN, Infinity, -Infinity];

const show = (label: string, parts: { type: string; value: string }[]): void => {
  let text = "";
  for (const p of parts) {
    text += p.type + "=" + p.value + " ";
  }
  console.log(label, text.trim());
};

// The plain number, whose integer field the groups cut into pieces.
for (const l of ["en-US", "de-DE", "hi-IN", "ar-EG", "fa-IR"]) {
  const f = new Intl.NumberFormat(l);
  for (const v of values) {
    show("number " + l, f.formatToParts(v));
  }
}

// A currency, a unit and a percent, each of which adds a field of its own and
// a literal where the pattern spaces them apart.
for (const v of values) {
  show("cur   ", new Intl.NumberFormat("de-DE", { style: "currency", currency: "EUR" }).formatToParts(v));
  show("cur   ", new Intl.NumberFormat("ja-JP", { style: "currency", currency: "JPY" }).formatToParts(v));
  show("cur   ", new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", currencyDisplay: "name" }).formatToParts(v));
  show("unit  ", new Intl.NumberFormat("en-US", { style: "unit", unit: "kilometer-per-hour" }).formatToParts(v));
  show("unit  ", new Intl.NumberFormat("fr-FR", { style: "unit", unit: "liter", unitDisplay: "long" }).formatToParts(v));
  show("pct   ", new Intl.NumberFormat("en-US", { style: "percent" }).formatToParts(v));
}

// The notations, which name the exponent's three pieces and the compact
// suffix. ICU writes no sign on a positive exponent, so the only one that
// reaches a part is the minus.
for (const v of values) {
  show("sci   ", new Intl.NumberFormat("en-US", { notation: "scientific" }).formatToParts(v));
  show("eng   ", new Intl.NumberFormat("en-US", { notation: "engineering" }).formatToParts(v));
  show("comp  ", new Intl.NumberFormat("en-US", { notation: "compact" }).formatToParts(v));
  show("comp  ", new Intl.NumberFormat("fr-FR", { notation: "compact", compactDisplay: "long" }).formatToParts(v));
}

// The signs, which are the value's and not the text's.
for (const v of values) {
  show("sign  ", new Intl.NumberFormat("en-US", { signDisplay: "always" }).formatToParts(v));
  show("sign  ", new Intl.NumberFormat("en-US", { signDisplay: "exceptZero" }).formatToParts(v));
  show("sign  ", new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", currencySign: "accounting" }).formatToParts(v));
}
show("sign  ", new Intl.NumberFormat("en-US", { signDisplay: "always" }).formatToParts(-0));

// A list, whose two fields cover the whole string between them.
const lists: string[][] = [[], ["one"], ["one", "two"], ["one", "two", "three"],
  ["a", "b", "c", "d"]];
for (const l of ["en-US", "de-DE", "ja-JP", "he-IL", "th-TH"]) {
  for (const xs of lists) {
    show("list  " + l, new Intl.ListFormat(l).formatToParts(xs));
    show("list  " + l, new Intl.ListFormat(l, { type: "disjunction" }).formatToParts(xs));
    show("list  " + l, new Intl.ListFormat(l, { type: "unit", style: "narrow" }).formatToParts(xs));
  }
}

// A date, whose fields are the pattern's and whose literals are what the
// pattern wrote between them. `dayPeriod` is one name for three ICU fields:
// am/pm, midnight/noon and the locale's own flexible period, which `zh-TW`
// writes where `en-US` writes `PM`.
const dates: Date[] = [
  new Date(Date.UTC(2026, 8, 4, 13, 45, 7, 123)),
  new Date(Date.UTC(1999, 11, 31, 23, 59, 59, 999)),
  new Date(Date.UTC(1970, 0, 1, 0, 0, 0, 0)),
];
for (const d of dates) {
  show("date  ", new Intl.DateTimeFormat("en-US", { timeZone: "UTC" }).formatToParts(d));
  show("date  ", new Intl.DateTimeFormat("en-US", { dateStyle: "full", timeStyle: "long", timeZone: "UTC" }).formatToParts(d));
  show("date  ", new Intl.DateTimeFormat("de-DE", { dateStyle: "full", timeStyle: "medium", timeZone: "UTC" }).formatToParts(d));
  show("date  ", new Intl.DateTimeFormat("ja-JP", { era: "long", year: "numeric", month: "long", day: "numeric", timeZone: "UTC" }).formatToParts(d));
  show("date  ", new Intl.DateTimeFormat("zh-TW", { hour: "numeric", minute: "2-digit", timeZone: "UTC" }).formatToParts(d));
  show("date  ", new Intl.DateTimeFormat("en-US", { second: "numeric", fractionalSecondDigits: 3, timeZone: "UTC" }).formatToParts(d));
  show("date  ", new Intl.DateTimeFormat("en-US", { timeZoneName: "long", hour: "numeric", timeZone: "America/New_York" }).formatToParts(d));
  show("date  ", new Intl.DateTimeFormat("th-TH-u-ca-buddhist", { dateStyle: "full", timeZone: "UTC" }).formatToParts(d));
  show("date  ", new Intl.DateTimeFormat("en-US", { dayPeriod: "long", hour: "numeric", timeZone: "UTC" }).formatToParts(d));
}

// The argument is a `Date` or the milliseconds one holds, which is node's own
// signature and is one double either way.
show("ms    ", new Intl.DateTimeFormat("en-US", { timeZone: "UTC" }).formatToParts(0));
show("ms    ", new Intl.DateTimeFormat("en-US", { timeZone: "UTC" }).formatToParts(1788529507123));

// The parts are an ordinary array of an ordinary record, so what a program
// does with them is what it does with any list.
const parts = new Intl.NumberFormat("en-US").formatToParts(-1234567.891);
console.log("count ", parts.length);
console.log("join  ", parts.map((p) => p.value).join(""));
console.log("groups", parts.filter((p) => p.type === "group").length);
console.log("print ", JSON.stringify(parts));
console.log("print ", new Intl.ListFormat("en-US").formatToParts(["x", "y"]));

// A part is named for the *style* that asked for it. ICU reports the `%` of a
// percent unit under the same field a percent style writes, and node calls the
// first `unit` and the second `percentSign`. So the two styles that produce
// the same character produce two different part names, and the range members
// answer the same way.
for (const v of [0.5, 12.5, -3]) {
  show("pctu  ", new Intl.NumberFormat("en-US", { style: "unit", unit: "percent" }).formatToParts(v));
  show("pctu  ", new Intl.NumberFormat("de-DE", { style: "unit", unit: "percent", unitDisplay: "narrow" }).formatToParts(v));
  show("pctu  ", new Intl.NumberFormat("en-US", { style: "unit", unit: "percent", unitDisplay: "long" }).formatToParts(v));
  show("pcts  ", new Intl.NumberFormat("en-US", { style: "percent" }).formatToParts(v));
  show("pcts  ", new Intl.NumberFormat("de-DE", { style: "percent" }).formatToParts(v));
}
console.log("rangeu", JSON.stringify(new Intl.NumberFormat("en-US", { style: "unit", unit: "percent" }).formatRangeToParts(1, 5)));
console.log("ranges", JSON.stringify(new Intl.NumberFormat("en-US", { style: "percent" }).formatRangeToParts(0.01, 0.05)));
