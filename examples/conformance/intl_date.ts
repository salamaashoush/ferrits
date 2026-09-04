// `Date.prototype.toLocaleString` and its two halves, which are
// `Intl.DateTimeFormat` with no object left over.
//
// What separates the three is one question the standard asks under the name
// `ToDateTimeOptions`, and it takes two parameters. *Required* is which fields,
// if the call wrote one, mean the call has already said what it wants;
// *defaults* is which are added when it has not. `toLocaleString` asks for a
// date and a time, `toLocaleDateString` for a date and `toLocaleTimeString`
// for a time, and `new Intl.DateTimeFormat` asks the first question and
// answers the second with a date alone.
//
// That is why `toLocaleDateString(l, { hour: "numeric" })` is a date *and* an
// hour: an hour is not one of the fields that way in counts as having been
// asked for, so the date defaults are added beside it. And it is why writing a
// `timeStyle` on that member is an error rather than a format.
//
// The formatter lives in a slot keyed on the locale and the options, so one of
// these in a loop opens one `UDateFormat` for the whole program. Node resolves
// the locale, reads the options and builds the pattern on every call.
//
// Every call here writes a zone. A format with no `timeZone` is the host's,
// which is not something a test can compare.

const stamps: number[] = [
  Date.UTC(2026, 8, 4, 13, 45, 7, 123),
  Date.UTC(1999, 11, 31, 23, 59, 59, 999),
  Date.UTC(2000, 0, 1, 0, 0, 0, 0),
  Date.UTC(1970, 0, 1, 12, 0, 0, 0),
];
const dates: Date[] = stamps.map((ms) => new Date(ms));

// The defaults, which are the whole of what each member adds on its own: a
// numeric date and a numeric time for the first, and one half each for the
// other two. The hour is the locale's own cycle in every case, `en-US` writing
// twelve and `de-DE` twenty-four without either being asked.
for (const d of dates) {
  console.log("all   ", d.toLocaleString("en-US", { timeZone: "UTC" }));
  console.log("all   ", d.toLocaleString("de-DE", { timeZone: "UTC" }));
  console.log("all   ", d.toLocaleString("ja-JP", { timeZone: "UTC" }));
  console.log("date  ", d.toLocaleDateString("en-US", { timeZone: "UTC" }));
  console.log("date  ", d.toLocaleDateString("de-DE", { timeZone: "UTC" }));
  console.log("date  ", d.toLocaleDateString("hi-IN", { timeZone: "UTC" }));
  console.log("time  ", d.toLocaleTimeString("en-US", { timeZone: "UTC" }));
  console.log("time  ", d.toLocaleTimeString("ja-JP", { timeZone: "UTC" }));
  console.log("time  ", d.toLocaleTimeString("ar-EG", { timeZone: "UTC" }));
}

// A style, which is CLDR's length pattern read whole and leaves no room for a
// default beside it.
for (const d of dates) {
  console.log("style ", d.toLocaleString("en-US", { dateStyle: "full", timeZone: "UTC" }));
  console.log("style ", d.toLocaleString("fr-FR", { dateStyle: "long", timeStyle: "short", timeZone: "UTC" }));
  console.log("style ", d.toLocaleDateString("de-DE", { dateStyle: "medium", timeZone: "UTC" }));
  console.log("style ", d.toLocaleTimeString("ko-KR", { timeStyle: "full", timeZone: "UTC" }));
}

// A field the call wrote, which stops the defaults for the ways in that count
// it and does not for the ways in that do not. `toLocaleString` of an hour is
// an hour; `toLocaleDateString` of one is a date and an hour, because an hour
// is not a date field.
for (const d of dates) {
  console.log("field ", d.toLocaleString("en-US", { hour: "numeric", timeZone: "UTC" }));
  console.log("field ", d.toLocaleDateString("en-US", { hour: "numeric", timeZone: "UTC" }));
  console.log("field ", d.toLocaleTimeString("en-US", { year: "numeric", timeZone: "UTC" }));
  console.log("field ", d.toLocaleDateString("en-US", { weekday: "long", timeZone: "UTC" }));
  console.log("field ", d.toLocaleString("es-ES", { month: "long", day: "numeric", timeZone: "UTC" }));
  console.log("field ", d.toLocaleTimeString("de-DE", { hour: "2-digit", minute: "2-digit", timeZone: "UTC" }));
}

// The hour cycle, which is not a fixed pair: `hour12: true` is h12 in `en-US`
// and h11 in `ja-JP`, because what decides it is which twelve-hour form CLDR
// allows the region.
//
// A written `hourCycle` reaches an hour the call wrote and not one these
// members supplied. `{ hourCycle: "h11", hour: "numeric" }` writes midnight as
// 0 and the same option with the hour left to the defaults writes 12, which is
// h12: where the hour is one of the defaults, the four cycles collapse to the
// two halves and the locale picks its own twelve-hour form. `hour12` wins over
// a cycle written beside it, which is the standard's rule and node's.
for (const d of dates) {
  console.log("cycle ", d.toLocaleString("en-US", { hour12: false, timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleString("de-DE", { hour12: true, timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleString("ja-JP", { hour12: true, timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleTimeString("en-GB", { hourCycle: "h11", timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleTimeString("ko-KR", { hourCycle: "h23", timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleString("en-US", { hourCycle: "h11", hour: "numeric", timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleString("en-US", { hourCycle: "h24", hour: "numeric", minute: "2-digit", timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleTimeString("ja-JP", { hourCycle: "h24", timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleTimeString("en-US", { hour12: true, hourCycle: "h23", hour: "numeric", timeZone: "UTC" }));
  console.log("cycle ", d.toLocaleString("fr-FR", { hourCycle: "h11", timeStyle: "medium", timeZone: "UTC" }));
}

// A zone the call names, and the zone names themselves. The generic forms fall
// back to the region's own display name where the metazone has none.
for (const d of dates) {
  console.log("zone  ", d.toLocaleString("en-US", { timeZone: "America/New_York" }));
  console.log("zone  ", d.toLocaleString("en-US", { timeZone: "Asia/Kolkata" }));
  console.log("zone  ", d.toLocaleTimeString("en-US", { timeZoneName: "short", timeZone: "Europe/Berlin" }));
  console.log("zone  ", d.toLocaleTimeString("en-US", { timeZoneName: "longGeneric", timeZone: "Europe/Berlin" }));
  console.log("zone  ", d.toLocaleTimeString("en-US", { timeZoneName: "longOffset", timeZone: "Australia/Sydney" }));
}

// The same call in a loop, which is where the slot shows: one formatter for
// the program rather than one per iteration.
let text = "";
for (let i = 0; i < 5; i++) {
  const d = new Date(Date.UTC(2026, 0, 1 + i, 9, 30, 0));
  text += d.toLocaleDateString("en-GB", { dateStyle: "medium", timeZone: "UTC" }) + ";";
}
console.log("loop  ", text);
