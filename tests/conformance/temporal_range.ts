// engine-lacks: browser a zone database, every zone reading UTC in a page
// What `Temporal` can represent, which is a `Date`'s span with a day of slack
// either side of it, and the five different things node says when a value is
// outside.
//
// Every class here used to accept anything and answer something: a
// `PlainDate` a day past the end printed, an `Instant` past 2^63 nanoseconds
// printed, and a `Duration` field past 2^53 printed. node throws for all of
// them, so each was a divergence rather than a range this surface simply did
// not police.
//
// Which of the messages a program sees is part of the surface, so they are
// separated here: a constructor handed a count says the count is out of range
// and a member that computed one says the instant is; a date outside the span
// says the date is not within the limits and a *date-time* whose instant is
// outside says the date-time is not; date arithmetic that ran off the end
// says the epoch days did; and a `PlainYearMonth`, whose bound is on the year
// and month rather than on a day, says only that it exceeded the range.
function say(what: string, f: () => string): void {
  try {
    console.log(what, "=", f());
  } catch (e) {
    console.log(what, "threw", (e as Error).name + ": " + (e as Error).message);
  }
}

const LIMIT = 8640000000000000000000n;

say("instant max", () => new Temporal.Instant(LIMIT).toString());
say("instant min", () => new Temporal.Instant(-LIMIT).toString());
say("instant max + 1", () => new Temporal.Instant(LIMIT + 1n).toString());
say("instant min - 1", () => new Temporal.Instant(-LIMIT - 1n).toString());
say("fromEpochNanoseconds", () => Temporal.Instant.fromEpochNanoseconds(LIMIT + 1n).toString());
say("fromEpochMilliseconds", () => Temporal.Instant.fromEpochMilliseconds(8640000000000001).toString());
say("fromEpochMilliseconds NaN", () => Temporal.Instant.fromEpochMilliseconds(NaN).toString());
say("instant add", () => new Temporal.Instant(LIMIT).add({ nanoseconds: 1 }).toString());
say("instant subtract", () => new Temporal.Instant(-LIMIT).subtract({ nanoseconds: 1 }).toString());
say("instant from text", () => Temporal.Instant.from("+275760-09-14T00:00:00Z").toString());

say("date max", () => Temporal.PlainDate.from("+275760-09-13").toString());
say("date min", () => Temporal.PlainDate.from("-271821-04-19").toString());
say("date over", () => Temporal.PlainDate.from("+275760-09-14").toString());
say("date under", () => Temporal.PlainDate.from("-271821-04-18").toString());
say("date add one", () => Temporal.PlainDate.from("+275760-09-13").add({ days: 1 }).toString());
say("date add two", () => Temporal.PlainDate.from("+275760-09-13").add({ days: 2 }).toString());
say("date subtract one", () => Temporal.PlainDate.from("-271821-04-19").subtract({ days: 1 }).toString());
say("date add a month", () => Temporal.PlainDate.from("+275760-09-13").add({ months: 1 }).toString());
say("date with", () => Temporal.PlainDate.from("+275760-09-13").with({ day: 14 }).toString());

say("datetime max", () => Temporal.PlainDateTime.from("+275760-09-13T23:59:59.999999999").toString());
say("datetime over", () => Temporal.PlainDateTime.from("+275760-09-14T00:00").toString());
say("datetime midnight", () => Temporal.PlainDateTime.from("-271821-04-19T00:00:00").toString());
say("datetime a nanosecond later", () => Temporal.PlainDateTime.from("-271821-04-19T00:00:00.000000001").toString());

say("year month max", () => Temporal.PlainYearMonth.from("+275760-09").toString());
say("year month over", () => Temporal.PlainYearMonth.from("+275760-10").toString());
say("year month min", () => Temporal.PlainYearMonth.from("-271821-04").toString());
say("year month under", () => Temporal.PlainYearMonth.from("-271821-03").toString());

say("zoned max", () => new Temporal.ZonedDateTime(LIMIT, "UTC").toString());
say("zoned over", () => new Temporal.ZonedDateTime(LIMIT + 1n, "UTC").toString());
say("zoned add", () => Temporal.ZonedDateTime.from("+275760-09-13T00:00:00+00:00[UTC]").add({ hours: 1 }).toString());
say("zoned from over", () => Temporal.ZonedDateTime.from("+275760-09-14T00:00:00+00:00[UTC]").toString());

say("duration max field", () => new Temporal.Duration(0, 0, 0, 0, 0, 0, 9007199254740991).toString());
say("duration over field", () => new Temporal.Duration(0, 0, 0, 0, 0, 0, 9007199254740992).toString());
say("duration mixed signs", () => new Temporal.Duration(1, -1).toString());
say("duration fraction", () => new Temporal.Duration(0, 0, 0, 0, 0, 0, 1.5).toString());
say("duration from record", () => Temporal.Duration.from({ seconds: 1e30 }).toString());
say("duration from text", () => Temporal.Duration.from("PT9007199254740992S").toString());
say("duration sum", () => Temporal.Duration.from({ seconds: 9007199254740991 }).add({ seconds: 1 }).toString());
// A field a member's own arithmetic answers is not held to the same bound,
// which is node's own asymmetry rather than one invented here: three thousand
// hours in nanoseconds is past 2^53 and node answers it.
say("duration rounded", () => Temporal.Duration.from({ hours: 3000 }).round({ largestUnit: "nanoseconds" }).toString());
