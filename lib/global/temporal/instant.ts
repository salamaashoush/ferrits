// `Temporal.Instant`: a point on the timeline, held as nanoseconds from the
// epoch.
//
// A `bigint` and not a double, which is the one place this surface needs one:
// a nanosecond count for any date a program cares about is past 2^53 within
// four months of 1970, so a double would round the field that the whole type
// is. Everything derived from it is a number again, because a millisecond
// count is inside the safe range for the next quarter of a million years.
//
// It carries no time zone. `toZonedDateTimeISO` is the member that reads one
// in, and it is the direction that always answers: an offset at an instant is
// a lookup, and it is the other way round that a transition makes ambiguous.

import { Duration, type DurationLike, type RoundingMode, type TimeUnit } from "./duration.ts";
import {
  checkInstant, checkNanoseconds, noValueOf, pad, padYear, rangeError, subsecond,
} from "./iso.ts";
import { canonicalZoneId } from "./tzif.ts";
import { dateFrom, isoMoment, PlainDateTime, type RoundOptions } from "./plain.ts";
import { ZonedDateTime } from "./zoned.ts";

const NS_PER_MS = 1000000n;
const NS_PER_DAY = 86400000000000n;

/// An instant a member derived, refused with the message node's derivation
/// gives rather than the one its constructor does. `iso.ts` has both and says
/// why the surface has two.
function derived(nanoseconds: bigint): Instant {
  return new Instant(checkInstant(nanoseconds));
}

export interface InstantDifferenceOptions {
  largestUnit?: TimeUnit;
}

export class Instant {
  get [Symbol.toStringTag](): string {
    return "Temporal.Instant";
  }

  readonly epochNanoseconds: bigint;

  constructor(epochNanoseconds: bigint) {
    this.epochNanoseconds = checkNanoseconds(epochNanoseconds);
  }

  static from(item: string | Instant): Instant {
    if (item instanceof Instant) {
      return item;
    }
    return parse(item);
  }

  static fromEpochMilliseconds(milliseconds: number): Instant {
    if (!Number.isInteger(milliseconds)) {
      throw rangeError("Temporal error: Expected finite integer.");
    }
    return derived(BigInt(milliseconds) * NS_PER_MS);
  }

  static fromEpochNanoseconds(nanoseconds: bigint): Instant {
    return new Instant(nanoseconds);
  }

  static compare(one: Instant, two: Instant): number {
    return one.epochNanoseconds < two.epochNanoseconds
      ? -1
      : one.epochNanoseconds > two.epochNanoseconds ? 1 : 0;
  }

  /// Rounded towards the past, so that the millisecond a nanosecond falls in
  /// is the one before it and not the one after: `new Date(i.epochMilliseconds)`
  /// has to name the same moment.
  get epochMilliseconds(): number {
    const ns = this.epochNanoseconds;
    const q = ns / NS_PER_MS;
    return Number(ns < 0n && q * NS_PER_MS !== ns ? q - 1n : q);
  }

  add(amount: Duration | DurationLike | string): Instant {
    return derived(this.epochNanoseconds + exact(amount));
  }

  subtract(amount: Duration | DurationLike | string): Instant {
    return derived(this.epochNanoseconds - exact(amount));
  }

  until(other: Instant, options?: InstantDifferenceOptions): Duration {
    return spread(other.epochNanoseconds - this.epochNanoseconds, options?.largestUnit ?? "second");
  }

  since(other: Instant, options?: InstantDifferenceOptions): Duration {
    return this.until(other, options).negated();
  }

  round(options: TimeUnit | RoundOptions): Instant {
    const opts: RoundOptions = typeof options === "string" ? { smallestUnit: options } : options;
    const day = floorDivBig(this.epochNanoseconds, NS_PER_DAY);
    const rest = this.epochNanoseconds - day * NS_PER_DAY;
    const step = new Duration(0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
      .with({ nanoseconds: Number(rest) })
      .round({ smallestUnit: opts.smallestUnit, largestUnit: "nanoseconds",
        roundingIncrement: opts.roundingIncrement ?? 1,
        roundingMode: opts.roundingMode ?? "halfExpand" });
    return derived(day * NS_PER_DAY + BigInt(step.nanoseconds));
  }

  equals(other: Instant): boolean {
    return this.epochNanoseconds === other.epochNanoseconds;
  }

  /// The clock at UTC, which is the one reading an instant can give without a
  /// time zone database under it.
  toPlainDateTimeISO(): PlainDateTime {
    const day = floorDivBig(this.epochNanoseconds, NS_PER_DAY);
    const rest = Number(this.epochNanoseconds - day * NS_PER_DAY);
    const date = dateFrom(Number(day));
    const sub = rest % 1000000000;
    const secs = (rest - sub) / 1000000000;
    return new PlainDateTime(date.year, date.month, date.day,
      Math.trunc(secs / 3600), Math.trunc(secs / 60) % 60, secs % 60,
      Math.trunc(sub / 1000000), Math.trunc(sub / 1000) % 1000, sub % 1000);
  }

  /// This instant read in a time zone, which is the direction that always
  /// answers: an offset is a lookup, and it is the other way round that a
  /// transition makes ambiguous.
  toZonedDateTimeISO(timeZone: string): ZonedDateTime {
    return new ZonedDateTime(this.epochNanoseconds, canonicalZoneId(timeZone));
  }

  toString(): string {
    const dt = this.toPlainDateTimeISO();
    return padYear(dt.year) + "-" + pad(dt.month, 2) + "-" + pad(dt.day, 2)
      + "T" + pad(dt.hour, 2) + ":" + pad(dt.minute, 2) + ":" + pad(dt.second, 2)
      + subsecond(dt.millisecond * 1000000 + dt.microsecond * 1000 + dt.nanosecond) + "Z";
  }

  /// The instant as the host's own clock reads it, which is what node writes
  /// with no zone named: an instant is a point on the line and the wall clock
  /// that shows it is the machine's.
  toLocaleString(locales?: string): string {
    return new Intl.DateTimeFormat(locales, {
      year: "numeric", month: "numeric", day: "numeric",
      hour: "numeric", minute: "numeric", second: "numeric",
    }).format(this.epochMilliseconds);
  }

  toJSON(): string {
    return this.toString();
  }

  valueOf(): number {
    throw noValueOf("Instant");
  }
}

function floorDivBig(a: bigint, b: bigint): bigint {
  const q = a / b;
  return a < 0n && q * b !== a ? q - 1n : q;
}

function exact(amount: Duration | DurationLike | string): bigint {
  const d = amount instanceof Duration ? amount : Duration.from(amount as string | DurationLike);
  return d.exactNanoseconds();
}

function spread(nanoseconds: bigint, largest: TimeUnit): Duration {
  return new Duration(0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
    .with({ nanoseconds: 0 })
    .add(fromNanoseconds(nanoseconds))
    .round({ largestUnit: largest });
}

/// A nanosecond count as a duration, split before it becomes a number.
///
/// The count is a `bigint` and every field of a `Duration` is a double, so
/// the split has to happen in the exact arithmetic: a difference of a few
/// months is past 2^53 in nanoseconds and would round on the way in.
function fromNanoseconds(total: bigint): Duration {
  const sign = total < 0n ? -1n : 1n;
  const left = total * sign;
  const seconds = left / 1000000000n;
  const sub = Number(left - seconds * 1000000000n);
  return new Duration(0, 0, 0, 0, 0, 0, Number(seconds) * Number(sign),
    Math.trunc(sub / 1000000) * Number(sign),
    (Math.trunc(sub / 1000) % 1000) * Number(sign),
    (sub % 1000) * Number(sign));
}

/// An ISO instant, which is a date and a time and an offset that is not
/// optional: a point on the timeline is not a reading of a clock.
function parse(text: string): Instant {
  const at = offsetAt(text);
  if (at < 0) {
    throw rangeError("`" + text + "` needs a UTC offset to name an instant");
  }
  const offset = readOffset(text.slice(at));
  const moment = isoMoment(text.slice(0, at));
  return derived(
    BigInt(moment.epochDay) * NS_PER_DAY + BigInt(moment.nanosecondOfDay)
      - BigInt(offset) * 60000000000n,
  );
}

/// Where the offset starts, which is the `Z` or the sign after the time. A
/// minus inside the date is not one, so the search starts after the `T`.
function offsetAt(text: string): number {
  const t = text.indexOf("T") >= 0 ? text.indexOf("T") : text.indexOf("t");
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

/// An offset in minutes, east of UTC positive.
function readOffset(text: string): number {
  if (text === "Z" || text === "z") {
    return 0;
  }
  const sign = text.charAt(0) === "-" ? -1 : 1;
  const hours = Number(text.slice(1, 3));
  const rest = text.charAt(3) === ":" ? text.slice(4, 6) : text.slice(3, 5);
  const minutes = rest === "" ? 0 : Number(rest);
  if (!Number.isInteger(hours) || !Number.isInteger(minutes)) {
    throw rangeError("`" + text + "` is not a UTC offset");
  }
  return sign * (hours * 60 + minutes);
}
