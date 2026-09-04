// tsc-diverges: TS2339 -- two members `@types/node` is behind the runtime on.
// `selectRange` has been on `PluralRules` since node v18, and a relative
// format's numeric part carries a `unit` its `RelativeTimeFormatPart` does
// not name. This file prints what node answers for both.
// The four members that take two values instead of one, and the six lists the
// package answers about itself.
//
// A range is not two formats with a dash between them. What collapses is the
// locale's: `de-DE` writes `3,00–5,00 €` with one currency symbol and `en-US`
// writes `$3.00 – $5.00` with two, and two numbers that turn out to be equal
// are `~5` rather than `5–5`. A date range collapses the same way, `Sep 4 – 6,
// 2026` sharing the month and the year, and one whose two ends fall in the
// same interval is written the way `format` would write it.
//
// `formatRangeToParts` carries a third key saying which half each piece came
// from, and getting it right is two walks rather than one: what ICU reports of
// the text *inside* a span is the digits and little else, no range names a
// sign at all, and `ja-JP` names the first half's currency and not the
// second's. So each half is formatted on its own and its fields are laid over
// the span, and what ICU reports of the range fills in around them.
//
// `Intl.supportedValuesOf` is the one member here that answers about the
// package rather than about a formatter, which is why a program that writes it
// carries the whole of the locale data.

const pairs: number[][] = [[3, 5], [5, 5], [-1, 1], [0, 0], [2.9, 3.1], [-5, -3],
  [1000, 1000000], [0.001, 0.002], [1e21, 1e22]];

for (const p of pairs) {
  const a = p[0] ?? 0;
  const b = p[1] ?? 0;
  console.log("plain ", new Intl.NumberFormat("en-US").formatRange(a, b));
  console.log("plain ", new Intl.NumberFormat("de-DE").formatRange(a, b));
  console.log("cur   ", new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).formatRange(a, b));
  console.log("cur   ", new Intl.NumberFormat("de-DE", { style: "currency", currency: "EUR" }).formatRange(a, b));
  console.log("cur   ", new Intl.NumberFormat("ja-JP", { style: "currency", currency: "USD" }).formatRange(a, b));
  console.log("cur   ", new Intl.NumberFormat("en-US", { style: "currency", currency: "EUR", currencyDisplay: "name" }).formatRange(a, b));
  console.log("unit  ", new Intl.NumberFormat("ja-JP", { style: "unit", unit: "celsius", unitDisplay: "long" }).formatRange(a, b));
  console.log("pct   ", new Intl.NumberFormat("en-US", { style: "percent" }).formatRange(a, b));
  console.log("comp  ", new Intl.NumberFormat("en-US", { notation: "compact" }).formatRange(a, b));
  console.log("sign  ", new Intl.NumberFormat("en-US", { signDisplay: "always" }).formatRange(a, b));
  console.log("ar    ", new Intl.NumberFormat("ar-EG", { style: "percent" }).formatRange(a, b));
}

// The same in pieces, which is where the two walks show.
for (const p of pairs) {
  const a = p[0] ?? 0;
  const b = p[1] ?? 0;
  console.log(JSON.stringify(new Intl.NumberFormat("en-US").formatRangeToParts(a, b)));
  console.log(JSON.stringify(new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).formatRangeToParts(a, b)));
  console.log(JSON.stringify(new Intl.NumberFormat("de-DE", { style: "currency", currency: "EUR" }).formatRangeToParts(a, b)));
  console.log(JSON.stringify(new Intl.NumberFormat("ja-JP", { style: "unit", unit: "celsius", unitDisplay: "long" }).formatRangeToParts(a, b)));
  console.log(JSON.stringify(new Intl.NumberFormat("ar-EG", { style: "currency", currency: "USD" }).formatRangeToParts(a, b)));
  console.log(JSON.stringify(new Intl.NumberFormat("en-US", { notation: "compact" }).formatRangeToParts(a, b)));
}

// A date range, whose skeleton is read back out of the pattern the format
// already holds: that is what makes both ways in work, a `dateStyle` having no
// skeleton of its own.
const spans: number[][] = [
  [Date.UTC(2026, 8, 4, 13, 0, 0), Date.UTC(2026, 8, 6, 15, 0, 0)],
  [Date.UTC(2026, 8, 4, 13, 0, 0), Date.UTC(2026, 8, 4, 13, 0, 0)],
  [Date.UTC(2026, 0, 1, 0, 0, 0), Date.UTC(2026, 11, 31, 23, 59, 59)],
  [Date.UTC(2025, 5, 15, 9, 30, 0), Date.UTC(2026, 5, 15, 9, 30, 0)],
  [Date.UTC(2026, 8, 4, 9, 0, 0), Date.UTC(2026, 8, 4, 17, 0, 0)],
];
for (const p of spans) {
  const a = p[0] ?? 0;
  const b = p[1] ?? 0;
  console.log("date  ", new Intl.DateTimeFormat("en-US", { timeZone: "UTC", dateStyle: "medium" }).formatRange(a, b));
  console.log("date  ", new Intl.DateTimeFormat("ja-JP", { timeZone: "UTC", dateStyle: "full" }).formatRange(a, b));
  console.log("date  ", new Intl.DateTimeFormat("de-DE", { timeZone: "UTC", dateStyle: "long", timeStyle: "short" }).formatRange(a, b));
  console.log("date  ", new Intl.DateTimeFormat("fr-FR", { timeZone: "UTC", year: "numeric", month: "long", day: "numeric" }).formatRange(a, b));
  console.log("date  ", new Intl.DateTimeFormat("en-GB", { timeZone: "UTC", hour: "numeric", minute: "2-digit" }).formatRange(a, b));
  console.log("date  ", new Intl.DateTimeFormat("ar-EG", { timeZone: "UTC", dateStyle: "short" }).formatRange(new Date(a), new Date(b)));
}

// A range's plural category is CLDR's plural *ranges* data, which neither end
// gives: `1–2` is `other` in English and `few` in Russian.
for (const p of [[1, 2], [0, 1], [1, 1], [2, 5], [0.5, 1.5], [100, 200], [1, 100]]) {
  const a = p[0] ?? 0;
  const b = p[1] ?? 0;
  console.log("plural", new Intl.PluralRules("en").selectRange(a, b),
    new Intl.PluralRules("ru").selectRange(a, b),
    new Intl.PluralRules("pl").selectRange(a, b),
    new Intl.PluralRules("ar").selectRange(a, b),
    new Intl.PluralRules("en", { type: "ordinal" }).selectRange(a, b),
    new Intl.PluralRules("en", { minimumFractionDigits: 1 }).selectRange(a, b));
}

// The six lists, each sorted and each under the name BCP-47 gives it.
// `as const`, because `supportedValuesOf` takes the six names rather than any
// string and an array literal widens to `string[]` without it.
for (const key of ["calendar", "collation", "currency", "numberingSystem", "timeZone", "unit"] as const) {
  const values = Intl.supportedValuesOf(key);
  console.log(key, values.length);
  for (const v of values) {
    console.log("  ", v);
  }
}

// `formatToParts` on the relative format, which is one record with an optional
// key rather than two shapes: the pieces the number covered name the unit the
// call passed and the text around them has no `unit` key at all, which
// `Object.keys` shows and a null could not have.
//
// The count is formatted the way ECMA-402 asks, which is the locale's own
// `minimumGroupingDigits`: `es` writes 1234 with no separator and 12345 with
// one, where the formatter ICU builds for a null groups both.
{
  const parts = new Intl.RelativeTimeFormat("en-US", { numeric: "always" }).formatToParts(-1, "day");
  console.log("keys  ", JSON.stringify(parts.map((p) => p.unit)));
  console.log("print ", parts);
}
for (const v of [-1, 1, 0, -3, 2, -1234.5, 100]) {
  for (const l of ["en-US", "es-ES", "de-DE", "ar-EG", "ja-JP"]) {
    console.log("rel   ", JSON.stringify(new Intl.RelativeTimeFormat(l, { numeric: "always" }).formatToParts(v, "day")));
    console.log("rel   ", JSON.stringify(new Intl.RelativeTimeFormat(l, { numeric: "auto", style: "short" }).formatToParts(v, "month")));
    console.log("grp   ", new Intl.RelativeTimeFormat(l).format(v, "year"));
  }
}

// A date range in pieces, which is the interval's own fields and spans over
// one text: no half is formatted alone, which the number range has to do.
{
  const f = new Intl.DateTimeFormat("en-US", { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" });
  const a = new Date(Date.UTC(2026, 8, 4, 9, 0));
  const b = new Date(Date.UTC(2026, 8, 6, 17, 30));
  console.log("drange", JSON.stringify(f.formatRangeToParts(a, b)));
  console.log("dsame ", JSON.stringify(f.formatRangeToParts(a, a)));
  console.log("dde   ", JSON.stringify(new Intl.DateTimeFormat("de-DE", { dateStyle: "full", timeZone: "UTC" }).formatRangeToParts(a, b)));
}
