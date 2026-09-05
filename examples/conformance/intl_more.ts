// tsc-diverges: TS2339 -- `@types/node` has no `firstDayOfWeek` on
// `Intl.Locale`. Node has the accessor and answers the `-u-fw-` keyword
// through it, which this file prints, so the types are behind the runtime.
//
// `Intl.Collator`, `Intl.RelativeTimeFormat` and `Intl.DisplayNames`, which
// are three more ICU surfaces bound the way the first three were: the options
// are read where they are written and become the constants ICU takes, and the
// formatter lives in the object rather than being rebuilt per call.
//
// `Collator` is the one that could not have existed under the locale tables
// this used to carry. `compare` answers an ordering and never a weight, so
// there is no way to read a collation out of node through its own surface;
// binding the library is what makes it possible at all. The Swedish ordering
// below is the case that shows it, `ä` sorting after `z` there and beside `a`
// in German, which is a difference in the collation table and not in any rule
// a generator could have read back.
//
// `numeric` and `caseFirst` are ICU *attributes* rather than locale keywords,
// and only `collation` goes on the identifier: it is the one that selects a
// different table. Writing all three into the identifier the way the BCP-47
// spelling suggests is a `U_ILLEGAL_ARGUMENT_ERROR` from `ucol_open`.

const de = new Intl.Collator("de-DE");
const sv = new Intl.Collator("sv-SE");
const words = ["ä", "z", "a", "o"];
console.log([...words].sort((x, y) => de.compare(x, y)).join(","));
console.log([...words].sort((x, y) => sv.compare(x, y)).join(","));
console.log(de.compare("a", "b"), de.compare("b", "a"), de.compare("a", "a"));

// The options, each of which is a different question of the same collator.
const numeric = new Intl.Collator("en", { numeric: true });
console.log(["item10", "item2", "item1"].sort((x, y) => numeric.compare(x, y)).join(","));
const base = new Intl.Collator("en", { sensitivity: "base" });
console.log(base.compare("a", "A"), base.compare("a", "á"), base.compare("a", "b"));
const upper = new Intl.Collator("en", { caseFirst: "upper" });
console.log(["a", "A", "b", "B"].sort((x, y) => upper.compare(x, y)).join(","));
// A collation of the locale's own rather than its default one.
const phone = new Intl.Collator("de-DE", { collation: "phonebk" });
console.log(["ö", "oe", "of"].sort((x, y) => phone.compare(x, y)).join(","));

// `numeric: "auto"` is a second ICU entry point rather than an option: it is
// what turns -1 day into the word the locale has for it, and falls back to the
// numeric spelling where it has none.
const rel = new Intl.RelativeTimeFormat("en", { numeric: "auto" });
console.log(rel.format(-1, "day"), "|", rel.format(0, "day"), "|", rel.format(2, "day"));
console.log(rel.format(-1, "week"), "|", rel.format(3, "month"), "|", rel.format(-4, "year"));
const always = new Intl.RelativeTimeFormat("en", { numeric: "always" });
console.log(always.format(-1, "day"), "|", always.format(0, "day"));
// The unit is an argument rather than an option, so it is not folded: the
// plural spelling is the same unit, which is what the standard says.
console.log(always.format(-2, "hours"), "|", always.format(-2, "hour"));
const fr = new Intl.RelativeTimeFormat("fr", { style: "short" });
console.log(fr.format(-1, "day"), "|", fr.format(5, "year"));
const narrow = new Intl.RelativeTimeFormat("ja", { style: "narrow", numeric: "auto" });
console.log(narrow.format(-1, "day"), "|", narrow.format(1, "day"));

// Six types over four ICU calls: the locale display names for three of them,
// `ucurr_getName` for a currency and the pattern generator's own field names
// for `dateTimeField`. The calendar is the one whose key this has to convert,
// BCP-47 spelling the Gregorian calendar `gregory` and ICU's resource `gregorian`.
const region = new Intl.DisplayNames("en", { type: "region" });
console.log(region.of("US"), "|", region.of("DE"), "|", region.of("JP"));
const lang = new Intl.DisplayNames("de", { type: "language" });
console.log(lang.of("en-GB"), "|", lang.of("fr"));
const standard = new Intl.DisplayNames("de", {
  type: "language",
  languageDisplay: "standard",
});
console.log(standard.of("en-GB"));
const script = new Intl.DisplayNames("en", { type: "script" });
console.log(script.of("Latn"), "|", script.of("Hans"));
const cur = new Intl.DisplayNames("en", { type: "currency" });
console.log(cur.of("EUR"), "|", cur.of("JPY"));
const cal = new Intl.DisplayNames("en", { type: "calendar" });
console.log(cal.of("gregory"), "|", cal.of("buddhist"));
const field = new Intl.DisplayNames("en", { type: "dateTimeField" });
console.log(field.of("year"), "|", field.of("weekOfYear"));

// `supportedLocalesOf` is per surface here as it is for the first three: what
// ICU carries for collation is a package of its own, and the relative units
// and the display names are keys in the locale's bundle.
console.log(Intl.Collator.supportedLocalesOf(["de-DE", "zz"]).join(","));
console.log(Intl.RelativeTimeFormat.supportedLocalesOf(["fr", "zz"]).join(","));
console.log(Intl.DisplayNames.supportedLocalesOf(["ja", "zz"]).join(","));

// `Intl.DurationFormat`, which ICU has no single call for: a duration is a
// list of measure-unit numbers joined by the *unit* list format, and the
// hours, minutes and seconds may collapse into one `5:06:07.008` instead.
//
// Three rules are the standard's rather than obvious. A unit the call gave a
// width of its own is shown whatever it holds, so `{ years: "long" }` of an
// hour and a half opens with `0 years`. A unit written numeric takes every
// unit under it with it, which is what makes `{ hours: "2-digit" }` of five
// days end `00:00:00`. And the digital fraction is truncated rather than
// rounded, so a second and a half at nought places is one.
const durations: { years?: number; months?: number; weeks?: number; days?: number; hours?: number; minutes?: number; seconds?: number; milliseconds?: number; microseconds?: number; nanoseconds?: number }[] = [
  { years: 1, months: 2, weeks: 3, days: 4, hours: 5, minutes: 6, seconds: 7, milliseconds: 8, microseconds: 9, nanoseconds: 10 },
  { hours: 1, minutes: 30 },
  { minutes: 5, seconds: 3 },
  { seconds: 0 },
  { hours: -1, minutes: -30 },
  { days: 5 },
  { milliseconds: 1500 },
];
for (const d of durations) {
  console.log("dur l ", new Intl.DurationFormat("en-US", { style: "long" }).format(d));
  console.log("dur s ", new Intl.DurationFormat("de-DE", { style: "short" }).format(d));
  console.log("dur n ", new Intl.DurationFormat("fr-FR", { style: "narrow" }).format(d));
  console.log("dur d ", new Intl.DurationFormat("ar-EG", { style: "digital" }).format(d));
  console.log("dur y ", new Intl.DurationFormat("en-US", { years: "long" }).format(d));
  console.log("dur 2 ", new Intl.DurationFormat("en-US", { hours: "2-digit", minutes: "2-digit" }).format(d));
  console.log("dur f0", new Intl.DurationFormat("en-US", { style: "digital", fractionalDigits: 0 }).format(d));
  console.log("dur ha", new Intl.DurationFormat("en-US", { style: "digital", hoursDisplay: "auto" }).format(d));
}
// The pieces, which carry the unit each belongs to. The text the list put
// between two of them belongs to neither and has no `unit` key at all, and
// nor does the colon between two numbers of the digital run.
for (const d of durations) {
  console.log("dp l  ", JSON.stringify(new Intl.DurationFormat("en-US", { style: "long" }).formatToParts(d)));
  console.log("dp d  ", JSON.stringify(new Intl.DurationFormat("de-DE", { style: "digital" }).formatToParts(d)));
  console.log("dp k  ", JSON.stringify(new Intl.DurationFormat("en-US", { style: "long" }).formatToParts(d).map((p) => p.unit)));
}
console.log("dur ro", JSON.stringify(new Intl.DurationFormat("en-US").resolvedOptions()));
console.log("dur ro", JSON.stringify(new Intl.DurationFormat("de-DE", { style: "digital" }).resolvedOptions()));
console.log("dur ro", JSON.stringify(new Intl.DurationFormat("en-US-u-nu-arab", { hours: "2-digit", minutes: "2-digit" }).resolvedOptions()));
console.log("dur ls", Intl.DurationFormat.supportedLocalesOf(["de-DE", "zz"]).join(","));

// `Intl.Locale`, which is a tag rather than a formatter: every member is a
// question `uloc_*` answers about one identifier, and the identifier is the
// whole of the state. It is the one surface here that opens nothing.
//
// Which key an identifier carries is a question of data rather than of
// spelling: `keyTypeData.res` is what turns a tag's `-u-co-` into
// `@collation=`, and without it in the slice the same tag reads back `@co=`
// and every keyword answered `undefined`.
for (const t of ["en-US", "zh-Hans-CN-u-ca-chinese-nu-hanidec", "de-DE-u-co-phonebk-kn-true-kf-upper", "ar-EG", "sr-Latn-RS", "en", "th-TH-u-ca-buddhist-hc-h23", "und", "nb-NO", "en-US-u-fw-mon"]) {
  const x = new Intl.Locale(t);
  console.log("loc   ", JSON.stringify({
    baseName: x.baseName, language: x.language, script: x.script, region: x.region,
    calendar: x.calendar, collation: x.collation, hourCycle: x.hourCycle,
    caseFirst: x.caseFirst, numeric: x.numeric, numberingSystem: x.numberingSystem,
    firstDayOfWeek: x.firstDayOfWeek, toString: x.toString(),
    maximize: x.maximize().toString(), minimize: x.minimize().toString(),
  }));
}
// The options, which are folded onto the identifier rather than kept beside
// it: two of them reach it here and nowhere else, a collator opening its own
// collation and a styled date pattern being read before its hour cycle.
{
  const x = new Intl.Locale("de", {
    calendar: "buddhist", numberingSystem: "arab", numeric: true,
    caseFirst: "upper", collation: "phonebk", hourCycle: "h23",
  });
  console.log("locopt", x.toString(), x.calendar, x.numberingSystem, x.numeric,
    x.caseFirst, x.collation, x.hourCycle);
}
