// engine-lacks: browser a zone database, every zone reading UTC in a page
// `Temporal`, which is a `lib/` module and not nine builtin types.
//
// Every class here is an ordinary TypeScript class compiled with the program
// that uses it, so the whole surface costs no `ty::BUILTINS` row and no `t!`,
// `Display` or `mir::rc_managed` arm. What made that possible is one mechanism
// rather than nine types: `GLOBAL_LIBRARIES` in `crates/ferrits/src/api/mod.rs` lets a global
// resolve to a library module, so a file naming `Temporal` gets `lib/global/temporal/`
// as a dependency it never wrote and the name resolves to that module's
// namespace. There is no importable spelling: `Temporal` is ECMAScript's
// global, not a surface this project invented, so it has exactly the one name
// node gives it.
//
// The calendar is ISO 8601 and nothing else, which every other calendar being
// a data table decides. `withCalendar` takes the literal `"iso8601"` and no
// other string, so asking for one is a compile error naming the calendar
// rather than a `RangeError` at run time. `ZonedDateTime` is the ninth class
// and has an example of its own, `zoned_date_time.ts`, the time zone database
// being a second question.

const date = Temporal.PlainDate.from("2026-09-03");
console.log(date.toString(), date.year, date.month, date.day, date.monthCode, date.calendarId);
console.log(date.dayOfWeek, date.dayOfYear, date.daysInMonth, date.daysInWeek, date.daysInYear);
console.log(date.monthsInYear, date.inLeapYear, date.weekOfYear, date.yearOfWeek);

// An expanded year is signed and six digits wide, which is the one place the
// format is not fixed width.
for (const text of ["1970-01-01", "2000-02-29", "0001-01-01", "-000001-12-31", "+012345-06-07"]) {
  const one = Temporal.PlainDate.from(text);
  console.log(one.toString(), one.dayOfWeek, one.dayOfYear, one.weekOfYear, one.yearOfWeek);
}

// A month is a length that depends on where it starts, so the day is brought
// inside the month it lands in and the calendar half of a duration moves
// before the clock half does.
console.log(Temporal.PlainDate.from("2024-01-31").add({ months: 1 }).toString());
console.log(date.add({ years: 1, months: 7, days: 20 }).toString());
console.log(date.subtract({ months: 11 }).toString(), date.with({ day: 1 }).toString());
console.log(date.withCalendar("iso8601").toString(), date.toString({ calendarName: "always" }));

// `since` is the negation of `until` and not the walk run the other way, which
// are two different answers: the walk starts where it is told to.
const later = Temporal.PlainDate.from("2027-02-28");
console.log(date.until(later).toString(), date.since(later).toString());
console.log(date.until(later, { largestUnit: "year" }).toString());
console.log(date.until(later, { largestUnit: "month" }).toString());
console.log(date.until(later, { largestUnit: "week" }).toString());
const leap = Temporal.PlainDate.from("2020-02-29");
console.log(leap.until(Temporal.PlainDate.from("2021-02-28"), { largestUnit: "year" }).toString());
console.log(Temporal.PlainDate.compare(date, later), date.equals(Temporal.PlainDate.from("2026-09-03")));

// A time keeps nanoseconds and writes as few fractional digits as say the
// value, so half a second is `.5` and not `.500`.
const time = Temporal.PlainTime.from("12:34:56.789012345");
console.log(time.toString(), time.hour, time.minute, time.second);
console.log(time.millisecond, time.microsecond, time.nanosecond);
console.log(Temporal.PlainTime.from("12:00:00.500").toString(), Temporal.PlainTime.from("01:02").toString());
console.log(time.add({ hours: 20 }).toString(), time.subtract({ minutes: 100 }).toString());
console.log(time.round({ smallestUnit: "minute" }).toString(), time.round({ smallestUnit: "second" }).toString());
console.log(time.until(Temporal.PlainTime.from("13:00")).toString());

const stamp = Temporal.PlainDateTime.from("2026-09-03T12:34:56.789");
console.log(stamp.toString(), stamp.toPlainDate().toString(), stamp.toPlainTime().toString());
console.log(stamp.add({ days: 1, hours: 2 }).toString(), stamp.subtract({ months: 1, minutes: 90 }).toString());
console.log(stamp.round({ smallestUnit: "hour" }).toString(), stamp.with({ day: 1 }).toString());
console.log(stamp.until(Temporal.PlainDateTime.from("2026-12-31T23:00"), { largestUnit: "month" }).toString());
console.log(stamp.withPlainTime({ hour: 6 }).toString(), stamp.withPlainTime().toString());

const month = Temporal.PlainYearMonth.from("2026-09");
console.log(month.toString(), month.daysInMonth, month.daysInYear, month.inLeapYear, month.monthCode);
console.log(month.add({ months: 17 }).toString(), month.toPlainDate({ day: 30 }).toString());
console.log(month.until(Temporal.PlainYearMonth.from("2029-02")).toString());

const anniversary = Temporal.PlainMonthDay.from("02-29");
console.log(anniversary.toString(), anniversary.monthCode, anniversary.day);
console.log(anniversary.toPlainDate({ year: 2024 }).toString(), anniversary.with({ day: 1 }).toString());

// An instant is nanoseconds from the epoch as a `bigint`, which is the one
// field of this surface a double could not hold: a nanosecond count passes
// 2^53 within four months of 1970.
const instant = Temporal.Instant.fromEpochMilliseconds(1700000000123);
console.log(instant.toString(), instant.epochMilliseconds, instant.epochNanoseconds);
console.log(Temporal.Instant.from("2023-11-14T22:13:20.123456789Z").toString());
console.log(Temporal.Instant.from("2023-11-14T22:13:20+01:00").toString());
console.log(Temporal.Instant.fromEpochNanoseconds(1700000000123456789n).toString());
console.log(instant.add({ hours: 2 }).toString(), instant.round({ smallestUnit: "minute" }).toString());
console.log(instant.until(Temporal.Instant.fromEpochMilliseconds(1700000060123)).toString());
console.log(Temporal.Instant.compare(instant, Temporal.Instant.fromEpochMilliseconds(0)));

// A duration holds its ten fields and converts none of them: a year is not a
// number of days, so `total` and `round` reach a day and no further, which is
// the same question node refuses for the same reason.
console.log(Temporal.Duration.from("P1Y2M3W4DT5H6M7.008009010S").toString());
console.log(new Temporal.Duration().toString(), Temporal.Duration.from({ seconds: -90 }).toString());
console.log(Temporal.Duration.from({ milliseconds: 1500 }).toString(), Temporal.Duration.from({ hours: 25 }).toString());
console.log(Temporal.Duration.from({ hours: 1, minutes: 30 }).total("minutes"));
console.log(Temporal.Duration.from({ days: 1 }).add({ hours: 1 }).toString());
console.log(Temporal.Duration.from({ seconds: 90 }).round({ largestUnit: "minutes" }).toString());
console.log(Temporal.Duration.from({ minutes: 90 }).round({ smallestUnit: "hours" }).toString());
console.log(Temporal.Duration.from({ days: -1 }).abs().toString(), Temporal.Duration.from({ days: 1 }).negated().toString());
console.log(Temporal.Duration.from({ days: 1 }).sign, new Temporal.Duration().blank);
console.log(Temporal.Duration.compare(Temporal.Duration.from({ hours: 1 }), Temporal.Duration.from({ minutes: 61 })));

// The clock, which is the only part of this surface that reads the host, so
// what is compared is the shape of the answer rather than the answer.
console.log(typeof Temporal.Now.instant().epochMilliseconds, typeof Temporal.Now.timeZoneId());
console.log(Temporal.Now.plainDateISO().toString().length >= 10);
console.log(Temporal.Now.plainDateTimeISO().toString().length >= 19);
console.log(Temporal.Now.plainTimeISO().toString().length >= 8);

// Every one of these is what node rejects too, and each names itself.
for (const text of ["2026-13-01", "not a date", "2026-09"]) {
  try {
    console.log(Temporal.PlainDate.from(text).toString());
  } catch (e) {
    console.log("rejected", e instanceof Error ? e.name : String(e));
  }
}
try {
  Temporal.Duration.from({ days: 1, hours: -1 });
} catch (e) {
  console.log("rejected", e instanceof Error ? e.name : String(e));
}
try {
  Temporal.Duration.from({ months: 1 }).total("days");
} catch (e) {
  console.log("rejected", e instanceof Error ? e.name : String(e));
}

// `toLocaleString`, which is `Intl.DateTimeFormat` over whichever fields the
// class carries: three for a date, three for a time, six for both. A plain
// value has no zone of its own, so the instant it goes through is UTC and the
// fields come out the way they went in; an `Instant` has no wall clock either
// and takes the host's, which is what node writes with no zone named.
//
// A zoned value is the one that names its zone at run time, which
// `Intl.DateTimeFormat` takes as an expression: a formatter carries the zone
// it was opened with, so a zone the compiler cannot see costs the slot and
// nothing else.
//
// None of them takes an option bag. One has to be written at the call for the
// skeleton to be a constant, and a method handed one has nowhere to write it.
const when = Temporal.ZonedDateTime.from("2026-09-04T13:45:07+02:00[Europe/Berlin]");
const point = Temporal.Instant.from("2026-09-04T13:45:07Z");
const day = Temporal.PlainDate.from("2026-09-04");
const clock = Temporal.PlainTime.from("13:45:07.123");
const both = Temporal.PlainDateTime.from("2026-09-04T13:45:07");
for (const tag of ["en-US", "en-GB", "de-DE", "fr-FR", "ja-JP", "ko-KR", "ar-EG", "hi-IN", "th-TH"]) {
  console.log("date  ", day.toLocaleString(tag));
  console.log("time  ", clock.toLocaleString(tag));
  console.log("both  ", both.toLocaleString(tag));
  console.log("zoned ", when.toLocaleString(tag));
}
console.log("zoned ", Temporal.ZonedDateTime.from("2026-09-04T13:45:07-04:00[America/New_York]").toLocaleString("en-US"));
console.log("zoned ", Temporal.ZonedDateTime.from("2026-01-15T08:00:00+09:00[Asia/Tokyo]").toLocaleString("ja-JP"));
console.log("point ", point.epochMilliseconds);

// A year-month and a month-day are formatted only where the format's calendar
// is the value's own, and this value's is `iso8601` while every locale's is
// its own. So both are a `RangeError` in node too, and this is that error
// rather than a gap here.
try {
  console.log(Temporal.PlainYearMonth.from("2026-09").toLocaleString("en-US"));
} catch (e) {
  console.log("rejected", e instanceof Error ? e.name : String(e), e instanceof Error ? e.message : "");
}
try {
  console.log(Temporal.PlainMonthDay.from("--09-04").toLocaleString("en-US"));
} catch (e) {
  console.log("rejected", e instanceof Error ? e.name : String(e), e instanceof Error ? e.message : "");
}

export {};

// The one member of the nine classes that had nowhere to go until
// `Intl.DurationFormat` was built. Every field is passed, zero or not, because
// the format drops what has nothing to say.
console.log(Temporal.Duration.from({ hours: 1, minutes: 30 }).toLocaleString("en-US"));
console.log(Temporal.Duration.from({ hours: 1, minutes: 30 }).toLocaleString("de-DE"));
console.log(Temporal.Duration.from({ years: 1, days: 2 }).toLocaleString("fr-FR"));
console.log(Temporal.Duration.from({ seconds: 90 }).toLocaleString("ja-JP"));
console.log(Temporal.Duration.from({ hours: -2, minutes: -15 }).toLocaleString("en-US"));

// A record naming none of the ten is a `TypeError` rather than a duration of
// nothing, where `new Temporal.Duration()` is a legitimate zero.
try {
  Temporal.Duration.from({});
  console.log("not rejected");
} catch (e) {
  console.log("rejected", e instanceof Error ? e.name : String(e), e instanceof Error ? e.message : "");
}
console.log(new Temporal.Duration().toString());
