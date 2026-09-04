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
