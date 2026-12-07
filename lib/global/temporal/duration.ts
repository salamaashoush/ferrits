// `Temporal.Duration`: a length of time as ten fields that all carry one sign.
//
// The three calendar fields are held and never converted. A year is not a
// number of days and a month is not either, so `total` and `round` reach only
// as far down as a day, which is 24 hours in the ISO calendar with no time
// zone under it. Node refuses the same question for the same reason: without
// a `relativeTo` there is no date for a month to be a length of.
//
// `relativeTo` is the part not built here, and it is refused by the option
// types rather than at run time: an options object carrying one is a property
// the interface does not declare, which is a compile error naming it. That is
// the same contract the API table keeps, kept by a library instead.

import { floorDiv, floorMod, noValueOf, rangeError, subsecond, typeError } from "./iso.ts";

/// The units `total` and `round` reach, which stop at a day.
export type TimeUnit =
  | "day" | "days"
  | "hour" | "hours"
  | "minute" | "minutes"
  | "second" | "seconds"
  | "millisecond" | "milliseconds"
  | "microsecond" | "microseconds"
  | "nanosecond" | "nanoseconds";

export type RoundingMode = "ceil" | "floor" | "expand" | "trunc" | "halfCeil"
  | "halfFloor" | "halfExpand" | "halfTrunc" | "halfEven";

export interface DurationLike {
  years?: number;
  months?: number;
  weeks?: number;
  days?: number;
  hours?: number;
  minutes?: number;
  seconds?: number;
  milliseconds?: number;
  microseconds?: number;
  nanoseconds?: number;
}

export interface DurationRoundOptions {
  smallestUnit?: TimeUnit;
  largestUnit?: TimeUnit;
  roundingIncrement?: number;
  roundingMode?: RoundingMode;
}

export interface DurationTotalOptions {
  unit: TimeUnit;
}

const NS_PER: bigint[] = [
  86400000000000n, 3600000000000n, 60000000000n, 1000000000n, 1000000n, 1000n, 1n,
];

/// The name this surface gives each of `NS_PER`, so a unit read out of an
/// options bag comes back as one of the union's own spellings rather than as
/// a `string` nothing will take.
export const TIME_UNIT_NAMES: TimeUnit[] =
  ["days", "hours", "minutes", "seconds", "milliseconds", "microseconds", "nanoseconds"];

export function asTimeUnit(unit: string): TimeUnit {
  const i = timeUnitIndex(unit);
  if (i < 0) {
    throw rangeError("`" + unit + "` is not a unit this surface measures in");
  }
  return TIME_UNIT_NAMES[i]!;
}

/// Which of `NS_PER` a unit names, or -1 where it is not one of them.
export function timeUnitIndex(unit: string): number {
  if (unit === "day" || unit === "days") return 0;
  if (unit === "hour" || unit === "hours") return 1;
  if (unit === "minute" || unit === "minutes") return 2;
  if (unit === "second" || unit === "seconds") return 3;
  if (unit === "millisecond" || unit === "milliseconds") return 4;
  if (unit === "microsecond" || unit === "microseconds") return 5;
  if (unit === "nanosecond" || unit === "nanoseconds") return 6;
  return -1;
}

/// One field against the sign the ones before it carried.
/// What a field may hold, and the messages node gives for each way of missing
/// it.
///
/// Three limits rather than one. A field is a `number` and has to be a whole
/// one; a duration's fields are held as 64-bit integers, so a value past that
/// is refused before anything is asked of it; and the specification's own
/// bound is 2^53, which is where a count of nanoseconds stops being exact.
///
/// The message for the middle one is the *path's* rather than the limit's:
/// node says one thing for a constructor, another for a record of fields and
/// a third for text, all for the same number. So it is passed in.
const MAX_FIELD = 9007199254740991;
const MAX_I64 = 9223372036854775807;
const HUGE_CTOR = "Temporal error: Integer out of range.";
const HUGE_FIELDS = "Temporal error: Duration field out of range.";
const HUGE_TEXT = "Temporal error: Provided Duration field value exceeds supported range.";
const INVALID = "Temporal error: Duration was not valid.";
/// 2^53 seconds in nanoseconds, less one, which is the widest length of time
/// the arithmetic here carries.
const MAX_TIME = 9007199254740991999999999n;

function agree(seen: number, value: number): number {
  if (value === 0) {
    return seen;
  }
  const sign = value < 0 ? -1 : 1;
  if (seen !== 0 && sign !== seen) {
    throw rangeError(INVALID);
  }
  return sign;
}

/// A construction this file's own arithmetic made, which is checked against
/// nothing.
///
/// node checks a field against 2^53 where a *program* supplies one and does
/// not where its own arithmetic answers one: `round({ largestUnit:
/// "nanoseconds" })` over three thousand hours answers a nanosecond count past
/// 2^53, and node answers it rather than refusing.
const RAW = "";

function balanced(
  years: number, months: number, weeks: number, days: number, hours: number,
  minutes: number, seconds: number, milliseconds: number, microseconds: number,
  nanoseconds: number,
): Duration {
  return new Duration(years, months, weeks, days, hours, minutes, seconds,
    milliseconds, microseconds, nanoseconds, RAW);
}

function whole(value: number, huge: string): number {
  // `Number.isInteger` is false for `NaN` and for either infinity, so it is
  // the finiteness test as well as the whole-number one.
  if (!Number.isInteger(value)) {
    throw rangeError("Temporal error: Expected finite integer.");
  }
  if (value > MAX_FIELD || value < -MAX_FIELD) {
    throw rangeError(value > MAX_I64 || value < -MAX_I64 ? huge : INVALID);
  }
  return value;
}

/// A length of time the arithmetic produced, which has its own bound and its
/// own message: the fields were each in range and their sum is not.
export function checkTime(nanoseconds: bigint): bigint {
  if (nanoseconds < -MAX_TIME || nanoseconds > MAX_TIME) {
    throw rangeError("Temporal error: TimeDuration exceeds maxTimeDuration.");
  }
  return nanoseconds;
}

export class Duration {
  get [Symbol.toStringTag](): string {
    return "Temporal.Duration";
  }

  readonly years: number;
  readonly months: number;
  readonly weeks: number;
  readonly days: number;
  readonly hours: number;
  readonly minutes: number;
  readonly seconds: number;
  readonly milliseconds: number;
  readonly microseconds: number;
  readonly nanoseconds: number;

  constructor(
    years: number = 0,
    months: number = 0,
    weeks: number = 0,
    days: number = 0,
    hours: number = 0,
    minutes: number = 0,
    seconds: number = 0,
    milliseconds: number = 0,
    microseconds: number = 0,
    nanoseconds: number = 0,
    /// The message a field wider than 64 bits gets, which is the *path's*
    /// rather than the limit's: node says one thing for a constructor, another
    /// for a record of fields and a third for text, all for the same number.
    /// `RAW` is this file's own arithmetic and is checked against nothing.
    ///
    /// A parameter rather than a flag on the module. A module binding is
    /// shared between this thread and every worker, so a flag set here would
    /// be read by a construction on the other one; this cannot be. It is not a
    /// parameter node's constructor has, and a program cannot reach it: the
    /// ten before it are what the type declares to anyone writing `new
    /// Temporal.Duration(...)`.
    huge: string = HUGE_CTOR,
  ) {
    if (huge === RAW) {
      this.years = years;
      this.months = months;
      this.weeks = weeks;
      this.days = days;
      this.hours = hours;
      this.minutes = minutes;
      this.seconds = seconds;
      this.milliseconds = milliseconds;
      this.microseconds = microseconds;
      this.nanoseconds = nanoseconds;
      return;
    }
    this.years = whole(years, huge);
    this.months = whole(months, huge);
    this.weeks = whole(weeks, huge);
    this.days = whole(days, huge);
    this.hours = whole(hours, huge);
    this.minutes = whole(minutes, huge);
    this.seconds = whole(seconds, huge);
    this.milliseconds = whole(milliseconds, huge);
    this.microseconds = whole(microseconds, huge);
    this.nanoseconds = whole(nanoseconds, huge);
    // Written out rather than walked over a list of the ten. Building one
    // allocates an array per construction, and a `Duration` is constructed by
    // every `add`, `until` and `round` in this surface: it was 1.5 million
    // arrays in a benchmark of 300,000 differences.
    let seen = 0;
    seen = agree(seen, this.years);
    seen = agree(seen, this.months);
    seen = agree(seen, this.weeks);
    seen = agree(seen, this.days);
    seen = agree(seen, this.hours);
    seen = agree(seen, this.minutes);
    seen = agree(seen, this.seconds);
    seen = agree(seen, this.milliseconds);
    seen = agree(seen, this.microseconds);
    agree(seen, this.nanoseconds);
  }

  static from(item: string | DurationLike): Duration {
    if (typeof item === "string") {
      return parse(item);
    }
    // A record naming none of the ten is a `TypeError` rather than a duration
    // of nothing, which is node's rule: `Temporal.Duration.from({})` says so
    // by name where `new Temporal.Duration()` is a legitimate zero.
    if (
      item.years === undefined && item.months === undefined &&
      item.weeks === undefined && item.days === undefined &&
      item.hours === undefined && item.minutes === undefined &&
      item.seconds === undefined && item.milliseconds === undefined &&
      item.microseconds === undefined && item.nanoseconds === undefined
    ) {
      throw typeError("Temporal error: Did not provide any valid Duration fields.");
    }
    return new Duration(
      item.years ?? 0, item.months ?? 0, item.weeks ?? 0, item.days ?? 0,
      item.hours ?? 0, item.minutes ?? 0, item.seconds ?? 0,
      item.milliseconds ?? 0, item.microseconds ?? 0, item.nanoseconds ?? 0,
      HUGE_FIELDS,
    );
  }

  /// Shorter is less, and a duration with a calendar field cannot be compared
  /// to one without a date to measure it against, which is node's rule too.
  static compare(one: Duration | DurationLike | string, two: Duration | DurationLike | string): number {
    const a = one instanceof Duration ? one : Duration.from(one as string | DurationLike);
    const b = two instanceof Duration ? two : Duration.from(two as string | DurationLike);
    const x = a.exactNanoseconds();
    const y = b.exactNanoseconds();
    return x < y ? -1 : x > y ? 1 : 0;
  }

  get sign(): number {
    const first = this.years !== 0 ? this.years
      : this.months !== 0 ? this.months
      : this.weeks !== 0 ? this.weeks
      : this.days !== 0 ? this.days
      : this.hours !== 0 ? this.hours
      : this.minutes !== 0 ? this.minutes
      : this.seconds !== 0 ? this.seconds
      : this.milliseconds !== 0 ? this.milliseconds
      : this.microseconds !== 0 ? this.microseconds
      : this.nanoseconds;
    return first === 0 ? 0 : first < 0 ? -1 : 1;
  }

  get blank(): boolean {
    return this.sign === 0;
  }

  /// Every field as nanoseconds, which only the time half can answer.
  ///
  /// Exact rather than a double: a duration of a few months of nanoseconds
  /// passes 2^53, and `total` rounds once at the end instead of drifting on
  /// the way there.
  exactNanoseconds(): bigint {
    if (this.years !== 0 || this.months !== 0 || this.weeks !== 0) {
      throw rangeError(
        "a duration with years, months or weeks has no length without a date to measure it from",
      );
    }
    return BigInt(this.days) * NS_PER[0]!
      + BigInt(this.hours) * NS_PER[1]!
      + BigInt(this.minutes) * NS_PER[2]!
      + BigInt(this.seconds) * NS_PER[3]!
      + BigInt(this.milliseconds) * NS_PER[4]!
      + BigInt(this.microseconds) * NS_PER[5]!
      + BigInt(this.nanoseconds);
  }

  negated(): Duration {
    return balanced(-this.years, -this.months, -this.weeks, -this.days, -this.hours,
      -this.minutes, -this.seconds, -this.milliseconds, -this.microseconds, -this.nanoseconds);
  }

  abs(): Duration {
    return this.sign < 0 ? this.negated() : this;
  }

  with(part: DurationLike): Duration {
    return new Duration(
      part.years ?? this.years, part.months ?? this.months, part.weeks ?? this.weeks,
      part.days ?? this.days, part.hours ?? this.hours, part.minutes ?? this.minutes,
      part.seconds ?? this.seconds, part.milliseconds ?? this.milliseconds,
      part.microseconds ?? this.microseconds, part.nanoseconds ?? this.nanoseconds,
      HUGE_FIELDS,
    );
  }

  add(other: Duration | DurationLike | string): Duration {
    return this.combine(other, 1);
  }

  subtract(other: Duration | DurationLike | string): Duration {
    return this.combine(other, -1);
  }

  private combine(other: Duration | DurationLike | string, sign: number): Duration {
    const o = other instanceof Duration ? other : Duration.from(other as string | DurationLike);
    if (this.years !== 0 || this.months !== 0 || this.weeks !== 0
      || o.years !== 0 || o.months !== 0 || o.weeks !== 0) {
      throw rangeError("Largest unit cannot be a calendar unit when adding two durations.");
    }
    return balance(checkTime(this.exactNanoseconds() + BigInt(sign) * o.exactNanoseconds()), 0);
  }

  /// How many of one unit this duration is, as a fraction.
  total(unit: TimeUnit | DurationTotalOptions): number {
    const name = typeof unit === "string" ? unit : unit.unit;
    const i = timeUnitIndex(name);
    if (i < 0) {
      throw rangeError("`" + name + "` is not a unit `total` can answer in");
    }
    const ns = this.exactNanoseconds();
    const per = NS_PER[i]!;
    const q = ns / per;
    const r = ns - q * per;
    return Number(q) + Number(r) / Number(per);
  }

  round(options: TimeUnit | DurationRoundOptions): Duration {
    const opts: DurationRoundOptions = typeof options === "string"
      ? { smallestUnit: options }
      : options;
    const small = timeUnitIndex(opts.smallestUnit ?? "nanoseconds");
    const large = timeUnitIndex(opts.largestUnit ?? "days");
    if (small < 0 || large < 0) {
      throw rangeError("`round` reaches units of a day and below");
    }
    const increment = opts.roundingIncrement ?? 1;
    const rounded = roundTo(this.exactNanoseconds(), NS_PER[small]! * BigInt(increment),
      opts.roundingMode ?? "halfExpand");
    return balance(rounded, large);
  }

  toString(): string {
    return write(this);
  }

  toJSON(): string {
    return write(this);
  }

  /// The duration in the locale's own words, which is `Intl.DurationFormat`
  /// over the ten fields this carries.
  ///
  /// Every field is passed, zero or not, because the format drops the ones
  /// that have nothing to say: a duration of an hour and a half is `1 hr, 30
  /// min` and not ten units of which eight are nought. It takes no option bag,
  /// as the other eight classes' do not: `new Intl.DurationFormat(...)` is
  /// where a program says something else.
  toLocaleString(locales?: string): string {
    return new Intl.DurationFormat(locales).format({
      years: this.years,
      months: this.months,
      weeks: this.weeks,
      days: this.days,
      hours: this.hours,
      minutes: this.minutes,
      seconds: this.seconds,
      milliseconds: this.milliseconds,
      microseconds: this.microseconds,
      nanoseconds: this.nanoseconds,
    });
  }

  valueOf(): number {
    throw noValueOf("Duration");
  }
}

/// Nanoseconds spread back over the fields, with nothing above `largest`.
function balance(total: bigint, largest: number): Duration {
  const sign = total < 0n ? -1 : 1;
  let left = total < 0n ? -total : total;
  const out: number[] = [0, 0, 0, 0, 0, 0, 0];
  for (let i = largest; i < 7; i++) {
    const per = NS_PER[i]!;
    out[i] = Number(left / per) * sign;
    left = left % per;
  }
  return balanced(0, 0, 0, out[0]!, out[1]!, out[2]!, out[3]!, out[4]!, out[5]!, out[6]!);
}

function roundTo(value: bigint, step: bigint, mode: RoundingMode): bigint {
  if (step <= 0n) {
    throw rangeError("a rounding increment is a positive whole number");
  }
  const q = value / step;
  const r = value - q * step;
  if (r === 0n) return value;
  const down = value < 0n ? q * step - step : q * step;
  const up = down + step;
  const half = (up - value) * 2n;
  const other = (value - down) * 2n;
  if (mode === "floor") return down;
  if (mode === "ceil") return up;
  if (mode === "trunc") return value < 0n ? up : down;
  if (mode === "expand") return value < 0n ? down : up;
  if (half > other) return down;
  if (half < other) return up;
  if (mode === "halfFloor") return down;
  if (mode === "halfCeil") return up;
  if (mode === "halfTrunc") return value < 0n ? up : down;
  if (mode === "halfEven") return (down / step) % 2n === 0n ? down : up;
  return value < 0n ? down : up;
}

function write(d: Duration): string {
  const sign = d.sign < 0 ? "-" : "";
  const abs = d.abs();
  let out = sign + "P";
  if (abs.years !== 0) out += abs.years + "Y";
  if (abs.months !== 0) out += abs.months + "M";
  if (abs.weeks !== 0) out += abs.weeks + "W";
  if (abs.days !== 0) out += abs.days + "D";
  // Exact, because these three carry the whole of a difference measured in
  // milliseconds and a month of them is past 2^53: the last three digits of
  // `PT108040291.612496376S` are what a double loses here.
  const sub = BigInt(abs.milliseconds) * 1000000n + BigInt(abs.microseconds) * 1000n
    + BigInt(abs.nanoseconds);
  const secs = BigInt(abs.seconds) + sub / 1000000000n;
  const rest = Number(sub % 1000000000n);
  let time = "";
  if (abs.hours !== 0) time += abs.hours + "H";
  if (abs.minutes !== 0) time += abs.minutes + "M";
  if (secs !== 0n || rest !== 0) {
    time += secs + subsecond(rest) + "S";
  }
  if (time !== "") out += "T" + time;
  // A duration of nothing still has to say so, and `P` alone is not a
  // duration: node writes the smallest unit it can, which is `PT0S`.
  return out === sign + "P" ? sign + "PT0S" : out;
}

/// An ISO 8601 duration, scanned rather than matched.
///
/// A pattern would say this in one line and this compiler's regexp engine has
/// no backtracking stack, so `(?:(\d+)Y)?` is a count over a group it refuses
/// by name. The scan is also where the ordering rule lives: `P1M1Y` is not a
/// duration, and a pattern that allowed each part independently would take it.
const DATE_UNITS = "YMWD";
const TIME_UNITS = "HMS";

function parse(text: string): Duration {
  let i = 0;
  let sign = 1;
  const head = text.charAt(0);
  if (head === "+" || head === "-") {
    sign = head === "-" ? -1 : 1;
    i = 1;
  }
  if (text.charAt(i).toUpperCase() !== "P") {
    throw rangeError("`" + text + "` is not an ISO 8601 duration");
  }
  i++;
  const parts: number[] = [0, 0, 0, 0, 0, 0, 0];
  let nanos = 0;
  let seen = 0;
  let any = false;
  let inTime = false;
  while (i < text.length) {
    const c = text.charAt(i).toUpperCase();
    if (c === "T") {
      if (inTime) {
        throw rangeError("`" + text + "` is not an ISO 8601 duration");
      }
      inTime = true;
      seen = 4;
      i++;
      continue;
    }
    const from = i;
    while (i < text.length && isDigit(text.charAt(i))) {
      i++;
    }
    if (i === from) {
      throw rangeError("`" + text + "` is not an ISO 8601 duration");
    }
    const value = Number(text.slice(from, i));
    let digits = "";
    const dot = text.charAt(i);
    if (dot === "." || dot === ",") {
      i++;
      const fracFrom = i;
      while (i < text.length && isDigit(text.charAt(i))) {
        i++;
      }
      digits = text.slice(fracFrom, i);
      if (digits === "" || digits.length > 9) {
        throw rangeError("`" + text + "` is not an ISO 8601 duration");
      }
    }
    const unit = text.charAt(i).toUpperCase();
    i++;
    const where = inTime ? TIME_UNITS.indexOf(unit) : DATE_UNITS.indexOf(unit);
    if (where < 0) {
      throw rangeError("`" + text + "` is not an ISO 8601 duration");
    }
    // `M` is months before the `T` and minutes after it, which is the whole
    // reason the two unit lists are separate.
    const at = inTime ? where + 4 : where;
    if (at < seen) {
      throw rangeError("`" + text + "` is not an ISO 8601 duration");
    }
    seen = at + 1;
    parts[at] = value;
    any = true;
    if (digits !== "") {
      // A fraction is only allowed on the last part, which is what stopping
      // here says: anything after it fails the ordering test above.
      if (at !== 6) {
        throw rangeError("only the smallest unit of a duration may be fractional");
      }
      nanos = Number(digits.padEnd(9, "0"));
      seen = 7;
    }
  }
  if (!any) {
    throw rangeError("`" + text + "` is not an ISO 8601 duration");
  }
  return new Duration(
    sign * parts[0]!, sign * parts[1]!, sign * parts[2]!, sign * parts[3]!,
    sign * parts[4]!, sign * parts[5]!, sign * parts[6]!,
    sign * Math.trunc(nanos / 1000000),
    sign * (Math.trunc(nanos / 1000) % 1000),
    sign * (nanos % 1000),
    HUGE_TEXT,
  );
}

function isDigit(c: string): boolean {
  return c >= "0" && c <= "9";
}
