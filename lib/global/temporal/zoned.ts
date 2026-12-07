// `Temporal.ZonedDateTime`: an instant, a calendar and a time zone, which is
// the one class of this surface where a wall clock and a point on the timeline
// are different things.
//
// Everything here is one of two conversions. An instant becomes a reading by
// adding the offset in effect at it, which is a lookup and always answers. A
// reading becomes an instant by subtracting an offset that has to be found
// first, and that is the direction with the problem: on the day a zone springs
// forward an hour of readings never happened, and on the day it falls back an
// hour of them happened twice. `disambiguation` is what the caller says about
// that, and `possibleFor` in `tzif.ts` is what produces the nought, one or two
// answers it chooses between.
//
// The zone data is `tzif.ts`, read from `/usr/share/zoneinfo`. No calendar but
// ISO 8601, as everywhere else in this surface: a `u-ca=` annotation naming
// another one is refused by name rather than accepted and ignored.

import { asTimeUnit, Duration, type DurationLike, type TimeUnit } from "./duration.ts";
import {
  checkInstant, checkNanoseconds, checkResolved, noValueOf, pad, padYear, rangeError, subsecond,
} from "./iso.ts";
import { Instant } from "./instant.ts";
import {
  dateFrom, dateDifference, PlainDate, PlainDateTime, PlainTime, shiftDate,
  type AssignOptions, type CalendarName, type DifferenceOptions, type Overflow,
  type PlainDateTimeLike, type PlainTimeLike, type RoundOptions,
} from "./plain.ts";
import { canonicalZoneId, Zone, zoneOf } from "./tzif.ts";

const NS_PER_SECOND = 1000000000n;
const NS_PER_MINUTE = 60000000000n;
const NS_PER_HOUR = 3600000000000n;
const NS_PER_DAY = 86400000000000n;
const ISO = "iso8601";

/// What a reading that names no single instant should answer.
///
/// `compatible` is what every other language settles on and what node does
/// without being asked: forward across a gap, and the first of a repeated
/// pair. `reject` is the one that refuses rather than choosing.
export type Disambiguation = "compatible" | "earlier" | "later" | "reject";

/// What to do with an offset the caller wrote that the zone disagrees with.
///
/// `use` keeps the offset and moves the reading, which is how a timestamp
/// recorded in a zone that has since changed its rules stays the instant it
/// was. `ignore` keeps the reading. `prefer` keeps the offset only where it is
/// one the zone could have meant, which is what settles a repeated hour.
/// `reject` refuses.
export type OffsetOption = "use" | "ignore" | "prefer" | "reject";

export type ShowOffset = "auto" | "never";
export type ShowTimeZone = "auto" | "never" | "critical";

export interface ZonedAssignOptions {
  overflow?: Overflow;
  disambiguation?: Disambiguation;
  offset?: OffsetOption;
}

export interface ZonedShowOptions {
  calendarName?: CalendarName;
  timeZoneName?: ShowTimeZone;
  offset?: ShowOffset;
}

export interface ZonedDateTimeLike extends PlainDateTimeLike {
  offset?: string;
  timeZone?: string;
}

export interface StartOfDayZone {
  timeZone: string;
  plainTime?: PlainTime | PlainTimeLike | string;
}

export interface TransitionOptions {
  direction: "next" | "previous";
}

export class ZonedDateTime {
  get [Symbol.toStringTag](): string {
    return "Temporal.ZonedDateTime";
  }

  private wall: PlainDateTime | undefined;
  private zone: Zone | undefined;

  readonly epochNanoseconds: bigint;

  constructor(
    epochNanoseconds: bigint,
    readonly timeZoneId: string,
    calendar: "iso8601" = "iso8601",
  ) {
    void calendar;
    this.epochNanoseconds = checkNanoseconds(epochNanoseconds);
  }

  static from(item: string | ZonedDateTimeLike, options?: ZonedAssignOptions): ZonedDateTime {
    if (typeof item === "string") {
      return parse(item, options);
    }
    const named = item.timeZone;
    if (named === undefined) {
      throw rangeError("a zoned date-time needs a time zone");
    }
    const id = canonicalZoneId(named);
    const dt = PlainDateTime.from({
      year: item.year, month: item.month, monthCode: item.monthCode, day: item.day,
      hour: item.hour, minute: item.minute, second: item.second,
      millisecond: item.millisecond, microsecond: item.microsecond, nanosecond: item.nanosecond,
    }, { overflow: options?.overflow ?? "constrain" });
    const at = item.offset;
    const written = at === undefined ? undefined : readOffset(at);
    return new ZonedDateTime(
      checkResolved(resolve(zoneOf(id), dt, written, options?.offset ?? "reject",
        options?.disambiguation ?? "compatible")),
      id,
    );
  }

  static compare(one: ZonedDateTime | string, two: ZonedDateTime | string): number {
    const a = typeof one === "string" ? ZonedDateTime.from(one) : one;
    const b = typeof two === "string" ? ZonedDateTime.from(two) : two;
    return a.epochNanoseconds < b.epochNanoseconds
      ? -1
      : a.epochNanoseconds > b.epochNanoseconds ? 1 : 0;
  }

  get calendarId(): string {
    return ISO;
  }

  get era(): undefined {
    return undefined;
  }

  get eraYear(): undefined {
    return undefined;
  }

  get year(): number {
    return this.clock().year;
  }

  get month(): number {
    return this.clock().month;
  }

  get monthCode(): string {
    return this.clock().monthCode;
  }

  get day(): number {
    return this.clock().day;
  }

  get hour(): number {
    return this.clock().hour;
  }

  get minute(): number {
    return this.clock().minute;
  }

  get second(): number {
    return this.clock().second;
  }

  get millisecond(): number {
    return this.clock().millisecond;
  }

  get microsecond(): number {
    return this.clock().microsecond;
  }

  get nanosecond(): number {
    return this.clock().nanosecond;
  }

  get dayOfWeek(): number {
    return this.clock().dayOfWeek;
  }

  get dayOfYear(): number {
    return this.clock().dayOfYear;
  }

  get weekOfYear(): number {
    return this.clock().weekOfYear;
  }

  get yearOfWeek(): number {
    return this.clock().yearOfWeek;
  }

  get daysInWeek(): number {
    return 7;
  }

  get daysInMonth(): number {
    return this.clock().daysInMonth;
  }

  get daysInYear(): number {
    return this.clock().daysInYear;
  }

  get monthsInYear(): number {
    return 12;
  }

  get inLeapYear(): boolean {
    return this.clock().inLeapYear;
  }

  get epochMilliseconds(): number {
    const q = this.epochNanoseconds / 1000000n;
    return Number(
      this.epochNanoseconds < 0n && q * 1000000n !== this.epochNanoseconds ? q - 1n : q,
    );
  }

  /// The offset in effect, to the second, which is a precision `toString` does
  /// not have: `Africa/Monrovia` was 44 minutes and 30 seconds behind UTC
  /// until 1972 and this is where that is visible.
  get offset(): string {
    return offsetText(this.offsetNanoseconds);
  }

  get offsetNanoseconds(): number {
    return this.zoneOf().offsetAt(secondsOf(this.epochNanoseconds)) * 1000000000;
  }

  /// How long this reading's day is, which is 24 hours except where a
  /// transition falls inside it. Fractional where the zone shifts by less than
  /// an hour: `Australia/Lord_Howe` moves by thirty minutes.
  get hoursInDay(): number {
    const start = this.startOfDay().epochNanoseconds;
    const next = startOfDayIn(this.zoneOf(), dateFrom(this.clock().toPlainDate().epochDay + 1));
    return Number(next - start) / 3600000000000;
  }

  startOfDay(): ZonedDateTime {
    return new ZonedDateTime(
      checkResolved(startOfDayIn(this.zoneOf(), this.clock().toPlainDate())),
      this.timeZoneId,
    );
  }

  /// The transition either side of this instant, or `null` where the zone has
  /// none in that direction.
  ///
  /// A transition is a change of *offset*. A file may write two entries where
  /// only the abbreviation differs, and neither node nor this reports one.
  getTimeZoneTransition(direction: "next" | "previous" | TransitionOptions): ZonedDateTime | null {
    const which = typeof direction === "string" ? direction : direction.direction;
    const at = secondsOf(this.epochNanoseconds);
    const found = which === "next"
      ? this.zoneOf().nextTransition(at)
      : this.zoneOf().previousTransition(at);
    if (found === undefined) {
      return null;
    }
    return new ZonedDateTime(BigInt(found) * NS_PER_SECOND, this.timeZoneId);
  }

  with(part: ZonedDateTimeLike, options?: ZonedAssignOptions): ZonedDateTime {
    const now = this.clock();
    const merged = PlainDateTime.from({
      year: part.year ?? now.year,
      month: part.month ?? now.month,
      day: part.day ?? now.day,
      hour: part.hour ?? now.hour,
      minute: part.minute ?? now.minute,
      second: part.second ?? now.second,
      millisecond: part.millisecond ?? now.millisecond,
      microsecond: part.microsecond ?? now.microsecond,
      nanosecond: part.nanosecond ?? now.nanosecond,
    }, { overflow: options?.overflow ?? "constrain" });
    const written = part.offset === undefined
      ? this.offsetNanoseconds / 1000000000
      : readOffset(part.offset);
    return new ZonedDateTime(
      checkResolved(resolve(this.zoneOf(), merged, written, options?.offset ?? "prefer",
        options?.disambiguation ?? "compatible")),
      this.timeZoneId,
    );
  }

  /// The same date with a different time of day, and the start of the day
  /// where none is given.
  withPlainTime(time?: PlainTime | PlainTimeLike | string): ZonedDateTime {
    if (time === undefined) {
      return this.startOfDay();
    }
    const at = time instanceof PlainTime ? time : PlainTime.from(time as string | PlainTimeLike);
    return new ZonedDateTime(
      checkResolved(resolve(this.zoneOf(), this.clock().toPlainDate().toPlainDateTime(at),
        undefined, "ignore", "compatible")),
      this.timeZoneId,
    );
  }

  /// The same instant read in another zone, which moves the clock and not the
  /// moment.
  withTimeZone(timeZone: string): ZonedDateTime {
    return new ZonedDateTime(this.epochNanoseconds, canonicalZoneId(timeZone));
  }

  withCalendar(calendar: "iso8601"): ZonedDateTime {
    void calendar;
    return this;
  }

  /// The calendar half walks the wall clock and the clock half is added to the
  /// instant, which is the order that makes a day a day and an hour an hour:
  /// adding one day across a spring-forward lands on the same wall clock 23
  /// hours later, and adding 24 hours lands an hour further on.
  add(amount: Duration | DurationLike | string, options?: AssignOptions): ZonedDateTime {
    return this.shift(asDuration(amount), 1, options?.overflow ?? "constrain");
  }

  subtract(amount: Duration | DurationLike | string, options?: AssignOptions): ZonedDateTime {
    return this.shift(asDuration(amount), -1, options?.overflow ?? "constrain");
  }

  until(other: ZonedDateTime, options?: DifferenceOptions): Duration {
    const largest = options?.largestUnit ?? "hour";
    if (!isDateUnit(largest)) {
      return nanosecondsAsDuration(other.epochNanoseconds - this.epochNanoseconds)
        .round({ largestUnit: asTimeUnit(largest) });
    }
    if (other.timeZoneId !== this.timeZoneId) {
      throw rangeError("a difference in calendar units needs both readings in one time zone");
    }
    return between(this, other, largest);
  }

  since(other: ZonedDateTime, options?: DifferenceOptions): Duration {
    return this.until(other, options).negated();
  }

  /// Rounds the wall clock and then asks the zone about the result, keeping
  /// this reading's offset where it is one the answer could have.
  ///
  /// A day is the exception: it is the length this zone's day actually is,
  /// which is why rounding 11am on a 23-hour day is not the same question as
  /// rounding it on a 24-hour one.
  round(options: TimeUnit | RoundOptions): ZonedDateTime {
    const opts: RoundOptions = typeof options === "string" ? { smallestUnit: options } : options;
    if (opts.smallestUnit === "day" || opts.smallestUnit === "days") {
      const start = this.startOfDay().epochNanoseconds;
      const end = startOfDayIn(this.zoneOf(), dateFrom(this.clock().toPlainDate().epochDay + 1));
      const step = nanosecondsAsDuration(this.epochNanoseconds - start)
        .round({ smallestUnit: "nanoseconds", largestUnit: "nanoseconds",
          roundingIncrement: Number(end - start), roundingMode: opts.roundingMode ?? "halfExpand" });
      return new ZonedDateTime(checkResolved(start + BigInt(step.nanoseconds)), this.timeZoneId);
    }
    const now = this.clock();
    const day = BigInt(now.toPlainDate().epochDay);
    const step = new Duration()
      .with({ nanoseconds: now.toPlainTime().nanosecondOfDay })
      .round({ smallestUnit: opts.smallestUnit, largestUnit: "nanoseconds",
        roundingIncrement: opts.roundingIncrement ?? 1,
        roundingMode: opts.roundingMode ?? "halfExpand" });
    const rounded = instantToDateTime(day * NS_PER_DAY + BigInt(step.nanoseconds));
    return new ZonedDateTime(
      checkResolved(resolve(this.zoneOf(), rounded, this.offsetNanoseconds / 1000000000,
        "prefer", "compatible")),
      this.timeZoneId,
    );
  }

  equals(other: ZonedDateTime): boolean {
    return this.epochNanoseconds === other.epochNanoseconds
      && this.timeZoneId === other.timeZoneId;
  }

  toInstant(): Instant {
    return new Instant(this.epochNanoseconds);
  }

  toPlainDate(): PlainDate {
    return this.clock().toPlainDate();
  }

  toPlainTime(): PlainTime {
    return this.clock().toPlainTime();
  }

  toPlainDateTime(): PlainDateTime {
    return this.clock();
  }

  /// The offset here is rounded to the minute, which is what the ISO grammar
  /// carries: `Africa/Monrovia` reads `-00:45` even where `offset` says
  /// `-00:44:30`. The instant is unaffected, being what the type holds.
  toString(options?: ZonedShowOptions): string {
    const dt = this.clock();
    const zone = options?.timeZoneName ?? "auto";
    const name = zone === "never" ? "" : "[" + (zone === "critical" ? "!" : "") + this.timeZoneId + "]";
    const calendar = options?.calendarName ?? "auto";
    const suffix = calendar === "always"
      ? "[u-ca=" + ISO + "]"
      : calendar === "critical" ? "[!u-ca=" + ISO + "]" : "";
    return padYear(dt.year) + "-" + pad(dt.month, 2) + "-" + pad(dt.day, 2)
      + "T" + pad(dt.hour, 2) + ":" + pad(dt.minute, 2) + ":" + pad(dt.second, 2)
      + subsecond(dt.millisecond * 1000000 + dt.microsecond * 1000 + dt.nanosecond)
      + (options?.offset === "never" ? "" : minuteOffsetText(this.offsetNanoseconds))
      + name + suffix;
  }

  /// The wall clock in this value's own zone, with the zone's short name
  /// after it: `2026-09-04T13:45:07+02:00[Europe/Berlin]` is
  /// `9/4/2026, 1:45:07 PM GMT+2` in `en-US`.
  ///
  /// The zone is an expression rather than a written string, which is the one
  /// option `Intl.DateTimeFormat` takes that way: a formatter carries the zone
  /// it was opened with, so a zone the compiler cannot see costs the slot and
  /// nothing else.
  toLocaleString(locales?: string): string {
    return new Intl.DateTimeFormat(locales, {
      year: "numeric", month: "numeric", day: "numeric",
      hour: "numeric", minute: "numeric", second: "numeric",
      timeZoneName: "short", timeZone: this.timeZoneId,
    }).format(this.epochMilliseconds);
  }

  toJSON(): string {
    return this.toString();
  }

  valueOf(): number {
    throw noValueOf("ZonedDateTime");
  }

  /// The wall clock, computed once. Every field but `epochNanoseconds` reads
  /// it, and finding it is a binary search over the zone's transitions.
  private clock(): PlainDateTime {
    if (this.wall === undefined) {
      this.wall = instantToDateTime(
        this.epochNanoseconds + BigInt(this.offsetNanoseconds),
      );
    }
    return this.wall;
  }

  private zoneOf(): Zone {
    if (this.zone === undefined) {
      this.zone = zoneOf(this.timeZoneId);
    }
    return this.zone;
  }

  private shift(amount: Duration, sign: number, how: Overflow): ZonedDateTime {
    const clock = BigInt(sign) * (
      BigInt(amount.hours) * NS_PER_HOUR + BigInt(amount.minutes) * NS_PER_MINUTE
      + BigInt(amount.seconds) * NS_PER_SECOND + BigInt(amount.milliseconds) * 1000000n
      + BigInt(amount.microseconds) * 1000n + BigInt(amount.nanoseconds)
    );
    if (amount.years === 0 && amount.months === 0 && amount.weeks === 0 && amount.days === 0) {
      return new ZonedDateTime(checkInstant(this.epochNanoseconds + clock), this.timeZoneId);
    }
    const now = this.clock();
    const moved = shiftDate(now.toPlainDate(), amount, sign, how);
    const at = resolve(this.zoneOf(), moved.toPlainDateTime(now.toPlainTime()),
      undefined, "ignore", "compatible");
    return new ZonedDateTime(checkInstant(at + clock), this.timeZoneId);
  }
}

/// The difference in calendar units, which is a walk over the wall clock with
/// the remainder taken as a length of time.
///
/// The day correction is the specification's and it is what a transition
/// makes necessary: the calendar walk can land past the target or short of it
/// by up to a day, because a day in this zone is not always 24 hours. So the
/// walk is tried, checked against the sign of what is left, and backed off.
function between(from: ZonedDateTime, to: ZonedDateTime, largest: string): Duration {
  if (from.epochNanoseconds === to.epochNanoseconds) {
    return new Duration();
  }
  const zone = zoneOf(from.timeZoneId);
  const start = from.toPlainDateTime();
  const end = to.toPlainDateTime();
  const sign = to.epochNanoseconds > from.epochNanoseconds ? 1 : -1;
  const clockSign = compareClock(end.toPlainTime(), start.toPlainTime());
  let correction = clockSign === -sign ? 1 : 0;
  const limit = sign === 1 ? 2 : 1;
  while (correction <= limit) {
    const landing = dateFrom(end.toPlainDate().epochDay - correction * sign);
    const at = resolve(zone, landing.toPlainDateTime(start.toPlainTime()),
      undefined, "ignore", "compatible");
    const left = to.epochNanoseconds - at;
    if (left === 0n || (left < 0n ? -1 : 1) !== -sign) {
      const walked = dateDifference(start.toPlainDate(), landing, largest);
      const rest = nanosecondsAsDuration(left).round({ largestUnit: "hours" });
      return walked.with({
        hours: rest.hours, minutes: rest.minutes, seconds: rest.seconds,
        milliseconds: rest.milliseconds, microseconds: rest.microseconds,
        nanoseconds: rest.nanoseconds,
      });
    }
    correction += 1;
  }
  throw rangeError("no calendar walk between these two readings lands inside a day of the second");
}

function compareClock(one: PlainTime, two: PlainTime): number {
  const a = one.nanosecondOfDay;
  const b = two.nanosecondOfDay;
  return a < b ? -1 : a > b ? 1 : 0;
}

function isDateUnit(unit: string): boolean {
  return unit === "year" || unit === "years" || unit === "month" || unit === "months"
    || unit === "week" || unit === "weeks" || unit === "day" || unit === "days";
}

function asDuration(amount: Duration | DurationLike | string): Duration {
  return amount instanceof Duration ? amount : Duration.from(amount as string | DurationLike);
}

/// A nanosecond count as a duration, split before it becomes a number: a
/// difference of a few months in nanoseconds is past 2^53.
function nanosecondsAsDuration(total: bigint): Duration {
  const sign = total < 0n ? -1 : 1;
  const left = sign < 0 ? -total : total;
  const seconds = left / NS_PER_SECOND;
  const sub = Number(left - seconds * NS_PER_SECOND);
  return new Duration(0, 0, 0, 0, 0, 0, Number(seconds) * sign,
    Math.trunc(sub / 1000000) * sign, (Math.trunc(sub / 1000) % 1000) * sign, (sub % 1000) * sign);
}

/// Whole seconds from the epoch, rounded towards the past so that the second
/// a nanosecond falls in is the one before it.
function secondsOf(nanoseconds: bigint): number {
  const q = nanoseconds / NS_PER_SECOND;
  return Number(nanoseconds < 0n && q * NS_PER_SECOND !== nanoseconds ? q - 1n : q);
}

/// A nanosecond count from the epoch as a reading, with no zone involved: the
/// caller has already added whatever offset there was.
function instantToDateTime(nanoseconds: bigint): PlainDateTime {
  let day = nanoseconds / NS_PER_DAY;
  if (nanoseconds < 0n && day * NS_PER_DAY !== nanoseconds) {
    day = day - 1n;
  }
  const rest = Number(nanoseconds - day * NS_PER_DAY);
  const date = dateFrom(Number(day));
  const sub = rest % 1000000000;
  const secs = (rest - sub) / 1000000000;
  return new PlainDateTime(date.year, date.month, date.day,
    Math.trunc(secs / 3600), Math.trunc(secs / 60) % 60, secs % 60,
    Math.trunc(sub / 1000000), Math.trunc(sub / 1000) % 1000, sub % 1000);
}

function startOfDayIn(zone: Zone, date: PlainDate): bigint {
  return resolve(zone, date.toPlainDateTime(new PlainTime()), undefined, "ignore", "compatible");
}

/// A reading and an offset the caller may or may not have written, as an
/// instant. This is `InterpretISODateTimeOffset`, and every way into this
/// class goes through it.
function resolve(
  zone: Zone,
  dt: PlainDateTime,
  written: number | undefined,
  how: OffsetOption,
  when: Disambiguation,
  toMinute: boolean = false,
): bigint {
  const clock = dt.toPlainTime().nanosecondOfDay;
  const sub = clock % 1000000000;
  const local = dt.toPlainDate().epochDay * 86400 + (clock - sub) / 1000000000;
  if (written !== undefined && how === "use") {
    return BigInt(local - written) * NS_PER_SECOND + BigInt(sub);
  }
  const possible = zone.possibleFor(local);
  if (written !== undefined && how !== "ignore") {
    for (let i = 0; i < possible.length; i++) {
      const candidate = local - possible[i]!;
      if (candidate === written || (toMinute && roundedToMinute(candidate) === written)) {
        return BigInt(possible[i]!) * NS_PER_SECOND + BigInt(sub);
      }
    }
    if (how === "reject") {
      throw rangeError(
        "`" + offsetText(written * 1000000000) + "` is not an offset this zone has at that reading",
      );
    }
  }
  return BigInt(disambiguate(zone, local, possible, when)) * NS_PER_SECOND + BigInt(sub);
}

/// Which of the instants a reading could name it does name.
///
/// The empty case is a reading inside a gap, and the shift is the width of
/// that gap: `compatible` and `later` step forward over it and `earlier` steps
/// back, which is what makes 02:30 on a spring-forward morning read as 03:30
/// one way and 01:30 the other.
function disambiguate(zone: Zone, local: number, possible: number[], when: Disambiguation): number {
  if (possible.length === 1) {
    return possible[0]!;
  }
  if (when === "reject") {
    throw rangeError(
      possible.length === 0
        ? "that reading does not exist in this time zone"
        : "that reading happens twice in this time zone",
    );
  }
  if (possible.length === 2) {
    return when === "later" ? possible[1]! : possible[0]!;
  }
  const gap = zone.offsetAt(local + 86400) - zone.offsetAt(local - 86400);
  if (when === "earlier") {
    const back = zone.possibleFor(local - gap);
    return back[back.length - 1]!;
  }
  return zone.possibleFor(local + gap)[0]!;
}

/// An offset in seconds to the nearest minute, away from zero at the half,
/// which is the precision ISO text carries.
function roundedToMinute(seconds: number): number {
  const sign = seconds < 0 ? -1 : 1;
  return sign * Math.round(Math.abs(seconds) / 60) * 60;
}

/// `±HH:MM`, and `±HH:MM:SS` where the zone is not a whole number of minutes
/// behind or ahead. This is the `offset` property and not what ISO text
/// carries.
function offsetText(nanoseconds: number): string {
  const sign = nanoseconds < 0 ? "-" : "+";
  const total = Math.abs(nanoseconds) / 1000000000;
  const seconds = total % 60;
  const minutes = Math.trunc(total / 60) % 60;
  const hours = Math.trunc(total / 3600);
  return sign + pad(hours, 2) + ":" + pad(minutes, 2)
    + (seconds === 0 ? "" : ":" + pad(seconds, 2));
}

/// The same to the minute, rounded away from zero at the half, which is what
/// the ISO grammar allows and what `toString` writes.
function minuteOffsetText(nanoseconds: number): string {
  const minutes = Math.abs(roundedToMinute(nanoseconds / 1000000000)) / 60;
  return (nanoseconds < 0 ? "-" : "+") + pad(Math.trunc(minutes / 60), 2) + ":" + pad(minutes % 60, 2);
}

/// An offset in seconds, east of UTC positive.
function readOffset(text: string): number {
  if (text === "Z" || text === "z") {
    return 0;
  }
  const sign = text.charAt(0) === "-" ? -1 : 1;
  const rest = text.slice(1);
  const parts = rest.indexOf(":") >= 0
    ? rest.split(":")
    : [rest.slice(0, 2), rest.slice(2, 4), rest.slice(4, 6)];
  const hours = Number(parts[0]!);
  const minutes = parts.length > 1 && parts[1]! !== "" ? Number(parts[1]!) : 0;
  const seconds = parts.length > 2 && parts[2]! !== "" ? Number(parts[2]!) : 0;
  if (!Number.isInteger(hours) || !Number.isInteger(minutes) || !Number.isInteger(seconds)) {
    throw rangeError("`" + text + "` is not a UTC offset");
  }
  return sign * (hours * 3600 + minutes * 60 + seconds);
}

/// An ISO string with a time zone annotation on it, which is the one part of
/// this grammar `PlainDateTime` does not have.
///
/// The annotation is required: a reading with no zone names no instant, and
/// node refuses it for the same reason.
function parse(text: string, options?: ZonedAssignOptions): ZonedDateTime {
  const open = text.indexOf("[");
  if (open < 0) {
    throw rangeError("`" + text + "` needs a time zone in brackets to name an instant");
  }
  let id = "";
  let at = open;
  while (at < text.length && text.charAt(at) === "[") {
    const close = text.indexOf("]", at);
    if (close < 0) {
      throw rangeError("`" + text + "` has an annotation that is never closed");
    }
    let body = text.slice(at + 1, close);
    if (body.charAt(0) === "!") {
      body = body.slice(1);
    }
    if (body.slice(0, 6) === "u-ca=i" && body.slice(6) === "so8601") {
      // The one calendar this surface has, written out.
    } else if (body.slice(0, 5) === "u-ca=") {
      throw rangeError("`" + body.slice(5) + "` is a calendar this surface does not have");
    } else if (body.indexOf("=") < 0 && id === "") {
      id = canonicalZoneId(body);
    }
    at = close + 1;
  }
  if (id === "" || at !== text.length) {
    throw rangeError("`" + text + "` is not a zoned date-time");
  }
  const head = text.slice(0, open);
  const mark = offsetAt(head);
  const offset = mark < 0 ? "" : head.slice(mark);
  const written = mark < 0 ? undefined : readOffset(offset);
  const exact = mark >= 0 && (head.charAt(mark) === "Z" || head.charAt(mark) === "z");
  const dt = PlainDateTime.from(mark < 0 ? head : head.slice(0, mark));
  // An offset written to the minute matches a zone that is seconds away from
  // it, because the minute is all the text could have said: `toString` writes
  // `-06:59` for `Canada/Saskatchewan` in 1903, whose offset is `-06:58:36`,
  // and reading that back has to answer the instant it came from.
  return new ZonedDateTime(
    checkResolved(resolve(zoneOf(id), dt, written, exact ? "use" : (options?.offset ?? "reject"),
      options?.disambiguation ?? "compatible", !subMinute(offset))),
    id,
  );
}

/// Whether an offset as written says anything finer than a minute.
function subMinute(offset: string): boolean {
  if (offset.indexOf(":") >= 0) {
    return offset.split(":").length > 2;
  }
  return offset.length > 5;
}

/// Where the offset starts in a reading, which is the `Z` or the sign after
/// the time. A minus inside the date is not one, so the search starts after
/// the `T`.
function offsetAt(text: string): number {
  const upper = text.indexOf("T");
  const lower = text.indexOf("t");
  const t = upper >= 0 ? upper : lower;
  if (t < 0) {
    return -1;
  }
  for (let i = t + 1; i < text.length; i++) {
    const c = text.charAt(i);
    if (c === "Z" || c === "z" || c === "+" || c === "-") {
      return i;
    }
  }
  return -1;
}
