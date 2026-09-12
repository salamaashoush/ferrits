// engine-lacks: browser a zone database, every zone reading UTC in a page
// `Temporal.ZonedDateTime`, which is the class the IANA database finishes.
//
// The other eight classes of that surface are exact arithmetic over an epoch
// and need no data at all. This one is a wall clock, and a wall clock is a
// function of where you are standing: the offset in effect at an instant, the
// two readings a repeated hour has, and the hour a spring-forward morning
// does not have.
//
// The data is `/usr/share/zoneinfo`, read as RFC 8536 TZif by
// `lib/global/temporal/tzif.ts`: a header, a sorted transition array, the offsets
// they switch between, and a POSIX rule for the years past the last one. Not
// ICU4X, which holds a zone timestamp to the quarter hour because its table
// exists to resolve a zone's *name*; 963 of tzdata 2026c's transitions do not
// land on one. `Africa/Monrovia` below is one of them, and it is why `offset`
// can say `-00:44:30`.
//
// Every zone named here has had its rules settled for decades, so what this
// compares is stable across tzdata releases.

const z = Temporal.ZonedDateTime.from("2026-11-01T01:30:45.123456789-04:00[America/New_York]");
console.log(z.toString(), z.timeZoneId, z.calendarId);
console.log(z.year, z.month, z.day, z.hour, z.minute, z.second);
console.log(z.millisecond, z.microsecond, z.nanosecond, z.monthCode, z.era, z.eraYear);
console.log(z.dayOfWeek, z.dayOfYear, z.weekOfYear, z.yearOfWeek, z.daysInWeek);
console.log(z.daysInMonth, z.daysInYear, z.monthsInYear, z.inLeapYear);
console.log(z.epochNanoseconds, z.epochMilliseconds, z.offset, z.offsetNanoseconds);

// The two days a year that are not 24 hours long, and the one zone that moves
// by half an hour rather than a whole one.
console.log(z.hoursInDay, z.startOfDay().toString());
console.log(Temporal.ZonedDateTime.from("2026-03-08T12:00[America/New_York]").hoursInDay);
console.log(Temporal.ZonedDateTime.from("2026-04-05T12:00[Australia/Lord_Howe]").hoursInDay);
// A zone that springs forward at midnight has no midnight that day, so the
// start of the day is the hour it does have.
console.log(Temporal.ZonedDateTime.from("2026-03-08T12:00[America/Havana]").startOfDay().toString());

// A reading inside a transition names two instants or none, and this is what
// the caller says about that. `compatible` is the default and is what every
// other language settles on: forward across a gap, first of a repeated pair.
const ways: ("compatible" | "earlier" | "later" | "reject")[] =
  ["compatible", "earlier", "later", "reject"];
for (const how of ways) {
  try {
    console.log("skipped", how, Temporal.ZonedDateTime.from(
      { year: 2026, month: 3, day: 8, hour: 2, minute: 30, timeZone: "America/New_York" },
      { disambiguation: how }).toString());
  } catch (e) {
    console.log("skipped", how, "rejected", e instanceof Error ? e.name : String(e));
  }
  try {
    console.log("repeated", how, Temporal.ZonedDateTime.from(
      { year: 2026, month: 11, day: 1, hour: 1, minute: 30, timeZone: "America/New_York" },
      { disambiguation: how }).toString());
  } catch (e) {
    console.log("repeated", how, "rejected", e instanceof Error ? e.name : String(e));
  }
}

// An offset the caller wrote is what settles a repeated hour without a
// disambiguation, and `use` is what keeps an old timestamp the instant it was
// even where the zone has since changed its rules.
const keeps: ("use" | "ignore" | "prefer" | "reject")[] = ["use", "ignore", "prefer", "reject"];
for (const how of keeps) {
  try {
    console.log("offset", how,
      Temporal.ZonedDateTime.from("2026-06-01T12:00:00-07:00[Europe/Berlin]", { offset: how }).toString());
  } catch (e) {
    console.log("offset", how, "rejected", e instanceof Error ? e.name : String(e));
  }
}
console.log(Temporal.ZonedDateTime.from("2026-11-01T01:30:00-05:00[America/New_York]").toString());
// A `Z` is exact: the text names an instant and the zone only reads it back.
console.log(Temporal.ZonedDateTime.from("2026-03-08T01:30:00Z[America/New_York]").toString());

// Adding a day moves the wall clock and adding 24 hours moves the instant,
// which are different answers across a transition.
const before = Temporal.ZonedDateTime.from("2026-03-07T02:30:00-05:00[America/New_York]");
console.log(before.add({ days: 1 }).toString(), before.add({ hours: 24 }).toString());
console.log(before.subtract({ days: 1 }).toString(), before.add({ months: 1, minutes: 90 }).toString());

const after = Temporal.ZonedDateTime.from("2026-03-09T02:30:00-04:00[America/New_York]");
const spans: ("year" | "month" | "week" | "day" | "hour" | "minute" | "second")[] =
  ["year", "month", "week", "day", "hour", "minute", "second"];
for (const unit of spans) {
  console.log("until", unit, before.until(after, { largestUnit: unit }).toString());
}
console.log(before.until(after).toString(), after.since(before).toString());
const winter = Temporal.ZonedDateTime.from("2026-01-15T12:00[America/New_York]");
const summer = Temporal.ZonedDateTime.from("2026-07-15T12:00[America/New_York]");
console.log(winter.until(summer, { largestUnit: "month" }).toString());
console.log(winter.until(summer, { largestUnit: "hour" }).toString());

// The transitions either side, and the years past the last one the file
// writes, which are the POSIX rule in its footer rather than a table entry.
const june = Temporal.ZonedDateTime.from("2026-06-01T00:00-04:00[America/New_York]");
console.log(june.getTimeZoneTransition("next")?.toString() ?? "none",
  june.getTimeZoneTransition("previous")?.toString() ?? "none");
console.log(Temporal.ZonedDateTime.from("2400-06-01T00:00[America/New_York]")
  .getTimeZoneTransition("next")?.toString() ?? "none");
console.log(Temporal.ZonedDateTime.from("2026-06-01T00:00+00:00[UTC]")
  .getTimeZoneTransition("next")?.toString() ?? "none");
console.log(Temporal.ZonedDateTime.from("1800-01-01T00:00[America/New_York]")
  .getTimeZoneTransition("previous")?.toString() ?? "none");

console.log(z.with({ hour: 5 }).toString(), z.with({ day: 2 }).toString());
console.log(z.withPlainTime(Temporal.PlainTime.from("08:00")).toString(), z.withPlainTime().toString());
console.log(z.withTimeZone("Europe/Berlin").toString(), z.withCalendar("iso8601").toString());
console.log(z.round("hour").toString(), z.round("day").toString());
console.log(z.round({ smallestUnit: "minute", roundingMode: "floor" }).toString());
console.log(z.toInstant().toString(), z.toPlainDate().toString(), z.toPlainTime().toString());
console.log(z.toPlainDateTime().toString(), z.toJSON());
console.log(z.equals(Temporal.ZonedDateTime.from(z.toString())), z.equals(z.withTimeZone("UTC")));
console.log(Temporal.ZonedDateTime.compare(z, z.add({ hours: 1 })));
console.log(new Temporal.ZonedDateTime(1772951400000000000n, "America/New_York").toString());
console.log(new Temporal.ZonedDateTime(0n, "UTC", "iso8601").toString());

// What `toString` may leave out, and the two annotations it may mark critical.
console.log(z.toString({ offset: "never" }), z.toString({ timeZoneName: "never" }));
console.log(z.toString({ offset: "never", timeZoneName: "never" }));
console.log(z.toString({ calendarName: "always" }), z.toString({ calendarName: "critical" }));
console.log(z.toString({ timeZoneName: "critical" }));

// The offset a zone can have that ISO text cannot write: `toString` rounds to
// the minute and reading it back finds the same instant anyway.
const monrovia = Temporal.ZonedDateTime.from("1971-01-01T00:00[Africa/Monrovia]");
console.log(monrovia.toString(), monrovia.offset, monrovia.offsetNanoseconds);
console.log(Temporal.ZonedDateTime.from(monrovia.toString()).epochNanoseconds === monrovia.epochNanoseconds);
const paris = Temporal.ZonedDateTime.from("1900-01-01T00:00[Europe/Paris]");
console.log(paris.toString(), paris.offset);

// An identifier is matched however it is written and comes back in the
// database's own spelling. A fixed offset is an identifier too.
for (const id of ["america/new_york", "Asia/Calcutta", "US/Eastern", "+05:30", "-08:00", "UTC", "Etc/GMT+5"]) {
  console.log(id, Temporal.ZonedDateTime.from("2026-06-01T12:00[" + id + "]").toString());
}

// The three ways into the class from the rest of the surface.
console.log(Temporal.Instant.from("2026-01-01T00:00:00Z").toZonedDateTimeISO("Asia/Tokyo").toString());
console.log(Temporal.PlainDate.from("2026-06-01").toZonedDateTime({ timeZone: "Europe/Berlin" }).toString());
console.log(Temporal.PlainDate.from("2026-06-01").toZonedDateTime("Europe/Berlin").toString());
console.log(Temporal.PlainDate.from("2026-06-01")
  .toZonedDateTime({ timeZone: "Europe/Berlin", plainTime: Temporal.PlainTime.from("10:00") }).toString());
console.log(Temporal.PlainDateTime.from("2026-03-08T02:30").toZonedDateTime("America/New_York").toString());
console.log(Temporal.PlainDateTime.from("2026-03-08T02:30")
  .toZonedDateTime("America/New_York", { disambiguation: "earlier" }).toString());

// The clock reads the host, so what is compared is the shape of the answer.
console.log(Temporal.Now.zonedDateTimeISO("UTC").toString().length >= 25);
console.log(Temporal.Now.zonedDateTimeISO().timeZoneId === Temporal.Now.timeZoneId());

// Every one of these is what node rejects too, and each names itself.
for (const text of ["2026-06-01T12:00", "2026-06-01T12:00[Not/AZone]", "2026-06-01T12:00[posix/UTC]"]) {
  try {
    console.log(Temporal.ZonedDateTime.from(text).toString());
  } catch (e) {
    console.log("rejected", e instanceof Error ? e.name : String(e));
  }
}
try {
  z.valueOf();
} catch (e) {
  console.log("rejected", e instanceof Error ? e.name : String(e));
}

export {};
