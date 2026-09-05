// `numberingSystem` and `calendar`, which are options as well as locale
// keywords and are the two places ECMA-402 lets a call say the same thing two
// ways. ICU takes either as a keyword on the identifier, so that is where the
// option becomes one.
//
// A value the data does not have is dropped rather than refused: `bogus` is a
// well-formed type and no numbering system, so it formats in `latn`, and
// `roman` is dropped too because it spells numbers in letters and ECMA-402
// admits only the digit systems. `ARAB` is dropped for the same reason a
// misspelling is: the standard's lists are lowercase.
//
// `iso8601` is the one calendar this build declines by name. CLDR gives it
// patterns and almost none of the names they ask for, and node fills those in
// itself rather than through ICU, so formatting it here would differ from
// node's in the month names, in the day of a date before the era and in the
// narrow era. bun formats it as ICU does, which is what this would.

const values: number[] = [0, 1, -1, 1234.5, 1e6, 0.001, -98765.4321];
const dates: Date[] = [
  new Date(Date.UTC(2026, 8, 4, 13, 45, 7)),
  new Date(Date.UTC(1970, 0, 1, 0, 0, 0)),
  new Date(Date.UTC(1999, 11, 31, 23, 59, 59)),
];

// The digit systems, written where the locale has another.
for (const v of values) {
  console.log("nu", new Intl.NumberFormat("en-US", { numberingSystem: "arab" }).format(v));
  console.log("nu", new Intl.NumberFormat("en-US", { numberingSystem: "deva" }).format(v));
  console.log("nu", new Intl.NumberFormat("ar-EG", { numberingSystem: "latn" }).format(v));
  console.log("nu", new Intl.NumberFormat("th-TH", { numberingSystem: "thai" }).format(v));
  console.log("nu", new Intl.NumberFormat("my-MM", { numberingSystem: "mymr" }).format(v));
  console.log("nu", new Intl.NumberFormat("zh-CN", { numberingSystem: "hanidec" }).format(v));
  // Dropped, each for its own reason, and each formatting as the locale would.
  console.log("no", new Intl.NumberFormat("en-US", { numberingSystem: "bogus" }).format(v));
  console.log("no", new Intl.NumberFormat("en-US", { numberingSystem: "roman" }).format(v));
  console.log("no", new Intl.NumberFormat("en-US", { numberingSystem: "ARAB" }).format(v));
  // The same option on `toLocaleString`, which is the same formatter with no
  // object left over.
  console.log("tl", v.toLocaleString("en-US", { numberingSystem: "arab", style: "percent" }));
}

// The calendars, which change the era, the year and the month names together.
for (const d of dates) {
  console.log("ca", new Intl.DateTimeFormat("en-US", { calendar: "japanese", dateStyle: "long", timeZone: "UTC" }).format(d));
  console.log("ca", new Intl.DateTimeFormat("ja-JP", { calendar: "japanese", era: "short", year: "numeric", month: "long", day: "numeric", timeZone: "UTC" }).format(d));
  console.log("ca", new Intl.DateTimeFormat("th-TH", { calendar: "buddhist", dateStyle: "full", timeZone: "UTC" }).format(d));
  console.log("ca", new Intl.DateTimeFormat("en-US", { calendar: "hebrew", dateStyle: "long", timeZone: "UTC" }).format(d));
  console.log("ca", new Intl.DateTimeFormat("ar-EG", { calendar: "islamic-civil", dateStyle: "long", timeZone: "UTC" }).format(d));
  console.log("ca", new Intl.DateTimeFormat("zh-CN", { calendar: "chinese", dateStyle: "medium", timeZone: "UTC" }).format(d));
  console.log("ca", new Intl.DateTimeFormat("fa-IR", { calendar: "persian", dateStyle: "long", timeZone: "UTC" }).format(d));
  console.log("ca", new Intl.DateTimeFormat("hi-IN", { calendar: "indian", dateStyle: "long", timeZone: "UTC" }).format(d));
  console.log("no", new Intl.DateTimeFormat("en-US", { calendar: "bogus", dateStyle: "long", timeZone: "UTC" }).format(d));
  // Both at once, and the same option on `toLocaleDateString`.
  console.log("both", new Intl.DateTimeFormat("th-TH", { calendar: "buddhist", numberingSystem: "thai", dateStyle: "long", timeZone: "UTC" }).format(d));
  console.log("tl", d.toLocaleDateString("en-US", { calendar: "japanese", timeZone: "UTC" }));
}

// The same thing written as a locale keyword, which is where the standard puts
// it and which a program may build at run time.
for (const d of dates) {
  console.log("tag", new Intl.DateTimeFormat("ja-JP-u-ca-japanese", { dateStyle: "long", timeZone: "UTC" }).format(d));
  console.log("tag", new Intl.DateTimeFormat("th-TH-u-ca-buddhist-nu-thai", { dateStyle: "full", timeZone: "UTC" }).format(d));
}
for (const v of values) {
  console.log("tag", new Intl.NumberFormat("th-TH-u-nu-thai").format(v));
  console.log("tag", new Intl.NumberFormat("ar-EG-u-nu-latn").format(v));
}
