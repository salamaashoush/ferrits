// The five plain types, which are a date, a time, and the three views of a
// date that drop part of it.
//
// One file because they name each other: a `PlainDate` answers a
// `PlainDateTime` and that one answers a `PlainDate` back, and an import cycle
// is refused here rather than resolved. Every one of them is the ISO calendar
// over `iso.ts`, so what is stored is the fields and what is computed is
// everything else.
//
// None of them carries a time zone, which is what makes all of it exact: a day
// is 24 hours, a month is what the calendar says, and there is no offset to
// look up. `zoned.ts` is the one that does look one up, and `toZonedDateTime`
// here is the way across: the two files name each other, which is a cycle
// nothing in either body reads as it runs.

import {
  checkDate, checkDateTime, checkEpochDays, dateFromEpochDay, dayOfWeekOf, dayOfYearOf,
  daysInMonthOf, daysInYearOf, epochDayOf, floorDiv, floorMod, fraction, isLeapYear,
  MAX_EPOCH_DAY, MIN_EPOCH_DAY, noValueOf, pad, padYear, rangeError, weekOfYearOf,
} from "./iso.ts";
import { asTimeUnit, Duration, type DurationLike, type RoundingMode, type TimeUnit } from "./duration.ts";
import {
  ZonedDateTime, type StartOfDayZone, type ZonedAssignOptions,
} from "./zoned.ts";

export type Overflow = "constrain" | "reject";
export type CalendarName = "auto" | "always" | "never" | "critical";

export interface AssignOptions {
  overflow?: Overflow;
}

export interface ShowCalendar {
  calendarName?: CalendarName;
}

export interface DifferenceOptions {
  largestUnit?: "year" | "years" | "month" | "months" | "week" | "weeks" | TimeUnit;
}

export interface RoundOptions {
  smallestUnit: TimeUnit;
  roundingIncrement?: number;
  roundingMode?: RoundingMode;
}

export interface PlainDateLike {
  year?: number;
  month?: number;
  monthCode?: string;
  day?: number;
}

export interface PlainTimeLike {
  hour?: number;
  minute?: number;
  second?: number;
  millisecond?: number;
  microsecond?: number;
  nanosecond?: number;
}

export interface PlainDateTimeLike {
  year?: number;
  month?: number;
  monthCode?: string;
  day?: number;
  hour?: number;
  minute?: number;
  second?: number;
  millisecond?: number;
  microsecond?: number;
  nanosecond?: number;
}

const ISO = "iso8601";
const NS_PER_DAY = 86400000000000;

function suffix(options: ShowCalendar | undefined): string {
  const how = options?.calendarName ?? "auto";
  return how === "always" || how === "critical" ? "[" + (how === "critical" ? "!" : "") + "u-ca=" + ISO + "]" : "";
}

/// `M09` for September, which is how the specification names a month without
/// a calendar to count it in.
function monthCodeOf(month: number): string {
  return "M" + pad(month, 2);
}

function monthFromCode(code: string): number {
  const n = Number(code.slice(1, 3));
  if (code.charAt(0) !== "M" || !Number.isInteger(n) || n < 1 || n > 12) {
    throw rangeError("`" + code + "` is not a month code");
  }
  return n;
}

/// A day of a month, brought inside the month or refused.
function checkDay(year: number, month: number, day: number, how: Overflow): number {
  const last = daysInMonthOf(year, month);
  if (day >= 1 && day <= last) {
    return day;
  }
  if (how === "reject") {
    throw rangeError("Parsed day value not in a valid range.");
  }
  return day < 1 ? 1 : last;
}

function checkMonth(month: number, how: Overflow): number {
  if (month >= 1 && month <= 12) {
    return month;
  }
  if (how === "reject") {
    throw rangeError("Parsed month value not in a valid range.");
  }
  return month < 1 ? 1 : 12;
}

function inRange(value: number, high: number, what: string, how: Overflow): number {
  if (value >= 0 && value <= high) {
    return value;
  }
  if (how === "reject") {
    throw rangeError("Parsed " + what + " value not in a valid range.");
  }
  return value < 0 ? 0 : high;
}

/// The digits of a year, with the sign an expanded one carries.
class Scan {
  at: number = 0;
  constructor(readonly text: string) {}

  done(): boolean {
    return this.at >= this.text.length;
  }

  peek(): string {
    return this.text.charAt(this.at);
  }

  take(what: string): boolean {
    if (this.peek() === what) {
      this.at++;
      return true;
    }
    return false;
  }

  expect(what: string): void {
    if (!this.take(what)) {
      throw rangeError("`" + this.text + "` is not an ISO 8601 value");
    }
  }

  digits(count: number): number {
    const from = this.at;
    while (this.at < this.text.length && this.at - from < count
      && this.peek() >= "0" && this.peek() <= "9") {
      this.at++;
    }
    if (this.at - from !== count) {
      throw rangeError("`" + this.text + "` is not an ISO 8601 value");
    }
    return Number(this.text.slice(from, this.at));
  }

  year(): number {
    if (this.take("-") || this.take("−")) {
      const y = this.digits(6);
      if (y === 0) {
        throw rangeError("`" + this.text + "` is not an ISO 8601 value");
      }
      return -y;
    }
    if (this.take("+")) {
      return this.digits(6);
    }
    return this.digits(4);
  }

  /// The fractional second as whole nanoseconds, padded on the right.
  fraction(): number {
    if (!this.take(".") && !this.take(",")) {
      return 0;
    }
    const from = this.at;
    while (this.at < this.text.length && this.peek() >= "0" && this.peek() <= "9") {
      this.at++;
    }
    const digits = this.text.slice(from, this.at);
    if (digits === "" || digits.length > 9) {
      throw rangeError("`" + this.text + "` is not an ISO 8601 value");
    }
    return Number(digits.padEnd(9, "0"));
  }

  /// `[u-ca=iso8601]` and the offset before it, both of which this surface
  /// reads and neither of which it keeps: the only calendar here is the ISO
  /// one and a plain type has no offset.
  end(): void {
    if (this.take("[")) {
      while (!this.done() && !this.take("]")) {
        this.at++;
      }
    }
    if (!this.done()) {
      throw rangeError("`" + this.text + "` is not an ISO 8601 value");
    }
  }
}

export class PlainDate {
  get [Symbol.toStringTag](): string {
    return "Temporal.PlainDate";
  }

  readonly year: number;
  readonly month: number;
  readonly day: number;

  constructor(year: number, month: number, day: number) {
    checkDate(year, month, day);
    this.year = year;
    this.month = month;
    this.day = day;
  }

  static from(item: string | PlainDateLike, options?: AssignOptions): PlainDate {
    const how = options?.overflow ?? "constrain";
    if (typeof item === "string") {
      const s = new Scan(item);
      const d = readDate(s);
      s.end();
      return d;
    }
    return fromDateFields(item, how);
  }

  static compare(one: PlainDate, two: PlainDate): number {
    const a = one.epochDay;
    const b = two.epochDay;
    return a < b ? -1 : a > b ? 1 : 0;
  }

  get epochDay(): number {
    return epochDayOf(this.year, this.month, this.day);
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

  get monthCode(): string {
    return monthCodeOf(this.month);
  }

  get dayOfWeek(): number {
    return dayOfWeekOf(this.epochDay);
  }

  get dayOfYear(): number {
    return dayOfYearOf(this.year, this.month, this.day);
  }

  get weekOfYear(): number {
    return weekOfYearOf(this.year, this.month, this.day).week;
  }

  get yearOfWeek(): number {
    return weekOfYearOf(this.year, this.month, this.day).year;
  }

  get daysInWeek(): number {
    return 7;
  }

  get daysInMonth(): number {
    return daysInMonthOf(this.year, this.month);
  }

  get daysInYear(): number {
    return daysInYearOf(this.year);
  }

  get monthsInYear(): number {
    return 12;
  }

  get inLeapYear(): boolean {
    return isLeapYear(this.year);
  }

  with(part: PlainDateLike, options?: AssignOptions): PlainDate {
    return fromDateFields({
      year: part.year ?? this.year,
      month: part.month ?? (part.monthCode === undefined ? this.month : undefined),
      monthCode: part.monthCode,
      day: part.day ?? this.day,
    }, options?.overflow ?? "constrain");
  }

  add(amount: Duration | DurationLike | string, options?: AssignOptions): PlainDate {
    return shiftDay(this, asDuration(amount), 1, options?.overflow ?? "constrain");
  }

  subtract(amount: Duration | DurationLike | string, options?: AssignOptions): PlainDate {
    return shiftDay(this, asDuration(amount), -1, options?.overflow ?? "constrain");
  }

  until(other: PlainDate, options?: DifferenceOptions): Duration {
    return dateDifference(this, other, options?.largestUnit ?? "day");
  }

  /// The negation of `until`, and not the walk run the other way.
  ///
  /// Those are two different answers: the calendar walk starts where it is
  /// told to, so from 29 February to 28 February the next year is eleven
  /// months and thirty days one way and a year less a day the other. The
  /// specification computes `until` and negates it, so this does too.
  since(other: PlainDate, options?: DifferenceOptions): Duration {
    return this.until(other, options).negated();
  }

  equals(other: PlainDate): boolean {
    return this.year === other.year && this.month === other.month && this.day === other.day;
  }

  /// The only calendar here, so the only argument this takes is its name.
  ///
  /// A literal type rather than a `string`: every other calendar is a data
  /// table nothing in this build carries, and node answers a `RangeError` for
  /// one at run time. Saying it in the parameter makes it a compile error
  /// naming the calendar instead, which is the contract this project keeps
  /// everywhere else.
  withCalendar(calendar: "iso8601"): PlainDate {
    void calendar;
    return this;
  }

  toPlainDateTime(time?: PlainTime | PlainTimeLike): PlainDateTime {
    const t = time === undefined
      ? new PlainTime()
      : time instanceof PlainTime ? time : PlainTime.from(time);
    return new PlainDateTime(this.year, this.month, this.day, t.hour, t.minute, t.second,
      t.millisecond, t.microsecond, t.nanosecond);
  }

  toPlainYearMonth(): PlainYearMonth {
    return new PlainYearMonth(this.year, this.month);
  }

  toPlainMonthDay(): PlainMonthDay {
    return new PlainMonthDay(this.month, this.day);
  }

  /// This date in a time zone, at the start of its day unless a clock is
  /// given. The start of a day is not always midnight: a zone that springs
  /// forward at midnight has none that day, and this answers the hour it does
  /// have.
  toZonedDateTime(item: string | StartOfDayZone): ZonedDateTime {
    if (typeof item === "string") {
      return ZonedDateTime.from({ year: this.year, month: this.month, day: this.day, timeZone: item });
    }
    const at = item.plainTime;
    if (at === undefined) {
      return ZonedDateTime.from({
        year: this.year, month: this.month, day: this.day, timeZone: item.timeZone,
      });
    }
    const t = at instanceof PlainTime ? at : PlainTime.from(at as string | PlainTimeLike);
    return ZonedDateTime.from({
      year: this.year, month: this.month, day: this.day, hour: t.hour, minute: t.minute,
      second: t.second, millisecond: t.millisecond, microsecond: t.microsecond,
      nanosecond: t.nanosecond, timeZone: item.timeZone,
    });
  }

  toString(options?: ShowCalendar): string {
    return padYear(this.year) + "-" + pad(this.month, 2) + "-" + pad(this.day, 2) + suffix(options);
  }

  /// The date in the locale's own order, which is `Intl.DateTimeFormat` over
  /// the fields this type carries: a numeric year, month and day.
  ///
  /// The zone is UTC and the instant is midnight there, which is what makes
  /// the three fields come out the way they went in. A plain date has no zone
  /// of its own and no instant either; going through one is the mechanism and
  /// not the meaning.
  ///
  /// It takes no options. An option bag has to be written at the call for the
  /// skeleton to be a constant, and a method handed one has nowhere to write
  /// it; `new Intl.DateTimeFormat(...)` is where a program says something
  /// else.
  toLocaleString(locales?: string): string {
    return new Intl.DateTimeFormat(locales, {
      year: "numeric", month: "numeric", day: "numeric", timeZone: "UTC",
    }).format(this.epochDay * 86400000);
  }

  toJSON(): string {
    return this.toString();
  }

  valueOf(): number {
    throw noValueOf("PlainDate");
  }
}

export class PlainTime {
  get [Symbol.toStringTag](): string {
    return "Temporal.PlainTime";
  }

  constructor(
    readonly hour: number = 0,
    readonly minute: number = 0,
    readonly second: number = 0,
    readonly millisecond: number = 0,
    readonly microsecond: number = 0,
    readonly nanosecond: number = 0,
  ) {}

  static from(item: string | PlainTimeLike, options?: AssignOptions): PlainTime {
    const how = options?.overflow ?? "constrain";
    if (typeof item === "string") {
      const s = new Scan(item);
      const t = readTime(s);
      s.end();
      return t;
    }
    return fromTimeFields(item, how);
  }

  static compare(one: PlainTime, two: PlainTime): number {
    const a = one.nanosecondOfDay;
    const b = two.nanosecondOfDay;
    return a < b ? -1 : a > b ? 1 : 0;
  }

  get nanosecondOfDay(): number {
    return ((this.hour * 60 + this.minute) * 60 + this.second) * 1000000000
      + this.millisecond * 1000000 + this.microsecond * 1000 + this.nanosecond;
  }

  with(part: PlainTimeLike, options?: AssignOptions): PlainTime {
    return fromTimeFields({
      hour: part.hour ?? this.hour,
      minute: part.minute ?? this.minute,
      second: part.second ?? this.second,
      millisecond: part.millisecond ?? this.millisecond,
      microsecond: part.microsecond ?? this.microsecond,
      nanosecond: part.nanosecond ?? this.nanosecond,
    }, options?.overflow ?? "constrain");
  }

  add(amount: Duration | DurationLike | string): PlainTime {
    return timeFromNanosecondOfDay(this.nanosecondOfDay + timePart(asDuration(amount)));
  }

  subtract(amount: Duration | DurationLike | string): PlainTime {
    return timeFromNanosecondOfDay(this.nanosecondOfDay - timePart(asDuration(amount)));
  }

  until(other: PlainTime, options?: DifferenceOptions): Duration {
    return timeDifference(this, other, options?.largestUnit ?? "hour");
  }

  since(other: PlainTime, options?: DifferenceOptions): Duration {
    return this.until(other, options).negated();
  }

  round(options: TimeUnit | RoundOptions): PlainTime {
    const opts: RoundOptions = typeof options === "string" ? { smallestUnit: options } : options;
    const step = new Duration(0, 0, 0, 0, 0, 0, 0, 0, 0, this.nanosecondOfDay)
      .round({ smallestUnit: opts.smallestUnit, largestUnit: "nanoseconds",
        roundingIncrement: opts.roundingIncrement ?? 1,
        roundingMode: opts.roundingMode ?? "halfExpand" });
    return timeFromNanosecondOfDay(step.nanoseconds);
  }

  equals(other: PlainTime): boolean {
    return this.nanosecondOfDay === other.nanosecondOfDay;
  }

  toString(): string {
    return pad(this.hour, 2) + ":" + pad(this.minute, 2) + ":" + pad(this.second, 2)
      + fraction(this.millisecond, this.microsecond, this.nanosecond);
  }

  /// The time of day the locale writes, which is the hour, the minute and the
  /// second at whichever cycle the locale prefers. The date behind it is the
  /// epoch and the zone is UTC, neither of which reaches the answer.
  toLocaleString(locales?: string): string {
    const ms = ((this.hour * 60 + this.minute) * 60 + this.second) * 1000 + this.millisecond;
    return new Intl.DateTimeFormat(locales, {
      hour: "numeric", minute: "numeric", second: "numeric", timeZone: "UTC",
    }).format(ms);
  }

  toJSON(): string {
    return this.toString();
  }

  valueOf(): number {
    throw noValueOf("PlainTime");
  }
}

export class PlainDateTime {
  get [Symbol.toStringTag](): string {
    return "Temporal.PlainDateTime";
  }

  readonly year: number;
  readonly month: number;
  readonly day: number;
  readonly hour: number;
  readonly minute: number;
  readonly second: number;
  readonly millisecond: number;
  readonly microsecond: number;
  readonly nanosecond: number;

  constructor(
    year: number,
    month: number,
    day: number,
    hour: number = 0,
    minute: number = 0,
    second: number = 0,
    millisecond: number = 0,
    microsecond: number = 0,
    nanosecond: number = 0,
  ) {
    checkDate(year, month, day);
    checkDateTime(
      year,
      month,
      day,
      ((hour * 60 + minute) * 60 + second) * 1000000000
        + millisecond * 1000000 + microsecond * 1000 + nanosecond,
    );
    this.year = year;
    this.month = month;
    this.day = day;
    this.hour = hour;
    this.minute = minute;
    this.second = second;
    this.millisecond = millisecond;
    this.microsecond = microsecond;
    this.nanosecond = nanosecond;
  }

  static from(item: string | PlainDateTimeLike, options?: AssignOptions): PlainDateTime {
    const how = options?.overflow ?? "constrain";
    if (typeof item === "string") {
      const s = new Scan(item);
      const d = readDate(s);
      let t = new PlainTime();
      if (s.take("T") || s.take("t") || s.take(" ")) {
        t = readTime(s);
      }
      s.end();
      return d.toPlainDateTime(t);
    }
    return fromDateFields(item, how).toPlainDateTime(fromTimeFields(item, how));
  }

  static compare(one: PlainDateTime, two: PlainDateTime): number {
    const d = PlainDate.compare(one.toPlainDate(), two.toPlainDate());
    return d !== 0 ? d : PlainTime.compare(one.toPlainTime(), two.toPlainTime());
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

  get monthCode(): string {
    return monthCodeOf(this.month);
  }

  get dayOfWeek(): number {
    return this.toPlainDate().dayOfWeek;
  }

  get dayOfYear(): number {
    return this.toPlainDate().dayOfYear;
  }

  get weekOfYear(): number {
    return this.toPlainDate().weekOfYear;
  }

  get yearOfWeek(): number {
    return this.toPlainDate().yearOfWeek;
  }

  get daysInWeek(): number {
    return 7;
  }

  get daysInMonth(): number {
    return daysInMonthOf(this.year, this.month);
  }

  get daysInYear(): number {
    return daysInYearOf(this.year);
  }

  get monthsInYear(): number {
    return 12;
  }

  get inLeapYear(): boolean {
    return isLeapYear(this.year);
  }

  /// The only calendar here, so the only argument this takes is its name.
  ///
  /// A literal type rather than a `string`: every other calendar is a data
  /// table nothing in this build carries, and node answers a `RangeError` for
  /// one at run time. Saying it in the parameter makes it a compile error
  /// naming the calendar instead, which is the contract this project keeps
  /// everywhere else.
  withCalendar(calendar: "iso8601"): PlainDateTime {
    void calendar;
    return this;
  }

  toPlainDate(): PlainDate {
    return new PlainDate(this.year, this.month, this.day);
  }

  toPlainTime(): PlainTime {
    return new PlainTime(this.hour, this.minute, this.second, this.millisecond,
      this.microsecond, this.nanosecond);
  }

  /// The date kept and the clock replaced, which is the one member here that
  /// is neither a `with` nor a conversion.
  withPlainTime(time?: PlainTime | PlainTimeLike): PlainDateTime {
    return this.toPlainDate().toPlainDateTime(time);
  }

  /// This reading in a time zone, which is where a clock becomes an instant
  /// and where `disambiguation` decides what a reading inside a transition
  /// means.
  toZonedDateTime(timeZone: string, options?: ZonedAssignOptions): ZonedDateTime {
    return ZonedDateTime.from({
      year: this.year, month: this.month, day: this.day, hour: this.hour, minute: this.minute,
      second: this.second, millisecond: this.millisecond, microsecond: this.microsecond,
      nanosecond: this.nanosecond, timeZone,
    }, options);
  }

  with(part: PlainDateTimeLike, options?: AssignOptions): PlainDateTime {
    const how = options?.overflow ?? "constrain";
    const date = this.toPlainDate().with({
      year: part.year, month: part.month, monthCode: part.monthCode, day: part.day,
    }, { overflow: how });
    const time = this.toPlainTime().with({
      hour: part.hour, minute: part.minute, second: part.second,
      millisecond: part.millisecond, microsecond: part.microsecond,
      nanosecond: part.nanosecond,
    }, { overflow: how });
    return date.toPlainDateTime(time);
  }

  add(amount: Duration | DurationLike | string, options?: AssignOptions): PlainDateTime {
    return this.shift(asDuration(amount), 1, options?.overflow ?? "constrain");
  }

  subtract(amount: Duration | DurationLike | string, options?: AssignOptions): PlainDateTime {
    return this.shift(asDuration(amount), -1, options?.overflow ?? "constrain");
  }

  private shift(amount: Duration, sign: number, how: Overflow): PlainDateTime {
    // The calendar half moves first and the clock half after it, which is the
    // order the specification fixes: a month is a length that depends on where
    // it starts, so adding one to the 31st and then an hour is not the same
    // program as the other way round.
    const date = shiftDate(this.toPlainDate(), amount, sign, how);
    const total = this.toPlainTime().nanosecondOfDay + sign * clockPart(amount);
    const carried = floorDiv(total, NS_PER_DAY);
    const rest = floorMod(total, NS_PER_DAY);
    return dateFrom(date.epochDay + carried).toPlainDateTime(timeFromNanosecondOfDay(rest));
  }

  until(other: PlainDateTime, options?: DifferenceOptions): Duration {
    return dateTimeDifference(this, other, options?.largestUnit ?? "day");
  }

  since(other: PlainDateTime, options?: DifferenceOptions): Duration {
    return this.until(other, options).negated();
  }

  round(options: TimeUnit | RoundOptions): PlainDateTime {
    const opts: RoundOptions = typeof options === "string" ? { smallestUnit: options } : options;
    const step = new Duration(0, 0, 0, 0, 0, 0, 0, 0, 0, this.toPlainTime().nanosecondOfDay)
      .round({ smallestUnit: opts.smallestUnit, largestUnit: "nanoseconds",
        roundingIncrement: opts.roundingIncrement ?? 1,
        roundingMode: opts.roundingMode ?? "halfExpand" });
    const carried = floorDiv(step.nanoseconds, NS_PER_DAY);
    const rest = floorMod(step.nanoseconds, NS_PER_DAY);
    return dateFrom(this.toPlainDate().epochDay + carried)
      .toPlainDateTime(timeFromNanosecondOfDay(rest));
  }

  equals(other: PlainDateTime): boolean {
    return PlainDateTime.compare(this, other) === 0;
  }

  toString(options?: ShowCalendar): string {
    return this.toPlainDate().toString() + "T" + this.toPlainTime().toString() + suffix(options);
  }

  /// Both halves, which is the six numeric fields: a date and a time in one
  /// format rather than two.
  toLocaleString(locales?: string): string {
    const day = epochDayOf(this.year, this.month, this.day) * 86400000;
    const time = ((this.hour * 60 + this.minute) * 60 + this.second) * 1000 + this.millisecond;
    return new Intl.DateTimeFormat(locales, {
      year: "numeric", month: "numeric", day: "numeric",
      hour: "numeric", minute: "numeric", second: "numeric", timeZone: "UTC",
    }).format(day + time);
  }

  toJSON(): string {
    return this.toString();
  }

  valueOf(): number {
    throw noValueOf("PlainDateTime");
  }
}

export class PlainYearMonth {
  get [Symbol.toStringTag](): string {
    return "Temporal.PlainYearMonth";
  }

  readonly year: number;
  readonly month: number;

  /// The bound here is on the year and the month rather than on a day, which
  /// is why it is not `checkDate` with a reference day: `+275760-09` is in
  /// range and every day of it is not.
  constructor(year: number, month: number) {
    if (
      year < -271821 || year > 275760
      || (year === -271821 && month < 4) || (year === 275760 && month > 9)
    ) {
      throw rangeError("Temporal error: Exceeded valid range.");
    }
    this.year = year;
    this.month = month;
  }

  static from(item: string | PlainDateLike, options?: AssignOptions): PlainYearMonth {
    const how = options?.overflow ?? "constrain";
    if (typeof item === "string") {
      const s = new Scan(item);
      const year = s.year();
      s.expect("-");
      const month = checkMonth(s.digits(2), "reject");
      // `2026-09-03` is a year and a month too, the day being read and
      // dropped, which is what node takes here.
      let day = 1;
      if (s.take("-")) {
        day = s.digits(2);
      }
      s.end();
      void day;
      return new PlainYearMonth(year, month);
    }
    const d = fromDateFields({ year: item.year, month: item.month, monthCode: item.monthCode, day: 1 }, how);
    return new PlainYearMonth(d.year, d.month);
  }

  static compare(one: PlainYearMonth, two: PlainYearMonth): number {
    return PlainDate.compare(one.toPlainDate({ day: 1 }), two.toPlainDate({ day: 1 }));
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

  get monthCode(): string {
    return monthCodeOf(this.month);
  }

  get daysInMonth(): number {
    return daysInMonthOf(this.year, this.month);
  }

  get daysInYear(): number {
    return daysInYearOf(this.year);
  }

  get monthsInYear(): number {
    return 12;
  }

  get inLeapYear(): boolean {
    return isLeapYear(this.year);
  }

  with(part: PlainDateLike, options?: AssignOptions): PlainYearMonth {
    return PlainYearMonth.from({
      year: part.year ?? this.year,
      month: part.month ?? (part.monthCode === undefined ? this.month : undefined),
      monthCode: part.monthCode,
    }, options);
  }

  add(amount: Duration | DurationLike | string, options?: AssignOptions): PlainYearMonth {
    return this.toPlainDate({ day: 1 }).add(amount, options).toPlainYearMonth();
  }

  subtract(amount: Duration | DurationLike | string, options?: AssignOptions): PlainYearMonth {
    return this.toPlainDate({ day: 1 }).subtract(amount, options).toPlainYearMonth();
  }

  until(other: PlainYearMonth, options?: DifferenceOptions): Duration {
    return dateDifference(this.toPlainDate({ day: 1 }), other.toPlainDate({ day: 1 }),
      options?.largestUnit ?? "year");
  }

  since(other: PlainYearMonth, options?: DifferenceOptions): Duration {
    return this.until(other, options).negated();
  }

  equals(other: PlainYearMonth): boolean {
    return this.year === other.year && this.month === other.month;
  }

  /// The only calendar here, so the only argument this takes is its name.
  ///
  /// A literal type rather than a `string`: every other calendar is a data
  /// table nothing in this build carries, and node answers a `RangeError` for
  /// one at run time. Saying it in the parameter makes it a compile error
  /// naming the calendar instead, which is the contract this project keeps
  /// everywhere else.
  withCalendar(calendar: "iso8601"): PlainYearMonth {
    void calendar;
    return this;
  }

  toPlainDate(part: { day: number }): PlainDate {
    return fromDateFields({ year: this.year, month: this.month, day: part.day }, "constrain");
  }

  toString(options?: ShowCalendar): string {
    return padYear(this.year) + "-" + pad(this.month, 2) + suffix(options);
  }

  /// Always a `RangeError`, which is node's answer and the standard's rule
  /// rather than a gap here.
  ///
  /// A year-month is formatted only where the format's calendar is the value's
  /// own, and this value's is `iso8601` while every locale's is its own:
  /// `en-US` resolves to `gregory` and `th-TH` to `buddhist`, so the two never
  /// match. `{ calendar: "iso8601" }` is what makes it work in node and is the
  /// one calendar this build declines, for reasons `NEXT-ICU.md` has.
  toLocaleString(locales?: string): string {
    void locales;
    throw rangeError("Mismatched calendars.");
  }

  toJSON(): string {
    return this.toString();
  }

  valueOf(): number {
    throw noValueOf("PlainYearMonth");
  }
}

export class PlainMonthDay {
  get [Symbol.toStringTag](): string {
    return "Temporal.PlainMonthDay";
  }

  constructor(readonly month: number, readonly day: number) {}

  static from(item: string | PlainDateLike, options?: AssignOptions): PlainMonthDay {
    const how = options?.overflow ?? "constrain";
    if (typeof item === "string") {
      const s = new Scan(item);
      s.take("-");
      s.take("-");
      let month = s.digits(2);
      s.expect("-");
      let day = s.digits(2);
      // `2026-09-03` is a month and a day as well, so a four-digit lead is a
      // year that is read and dropped: a month-day has no year to keep.
      if (s.take("-")) {
        month = day;
        day = s.digits(2);
      }
      s.end();
      month = checkMonth(month, "reject");
      return new PlainMonthDay(month, checkDay(1972, month, day, "reject"));
    }
    const code = item.monthCode;
    const month = code === undefined ? checkMonth(item.month ?? 1, how) : monthFromCode(code);
    return new PlainMonthDay(month, checkDay(1972, month, item.day ?? 1, how));
  }

  get calendarId(): string {
    return ISO;
  }

  get monthCode(): string {
    return monthCodeOf(this.month);
  }

  with(part: PlainDateLike, options?: AssignOptions): PlainMonthDay {
    return PlainMonthDay.from({
      month: part.month ?? (part.monthCode === undefined ? this.month : undefined),
      monthCode: part.monthCode,
      day: part.day ?? this.day,
    }, options);
  }

  equals(other: PlainMonthDay): boolean {
    return this.month === other.month && this.day === other.day;
  }

  /// The only calendar here, so the only argument this takes is its name.
  ///
  /// A literal type rather than a `string`: every other calendar is a data
  /// table nothing in this build carries, and node answers a `RangeError` for
  /// one at run time. Saying it in the parameter makes it a compile error
  /// naming the calendar instead, which is the contract this project keeps
  /// everywhere else.
  withCalendar(calendar: "iso8601"): PlainMonthDay {
    void calendar;
    return this;
  }

  toPlainDate(part: { year: number }): PlainDate {
    return fromDateFields({ year: part.year, month: this.month, day: this.day }, "constrain");
  }

  toString(options?: ShowCalendar): string {
    return pad(this.month, 2) + "-" + pad(this.day, 2) + suffix(options);
  }

  /// Always a `RangeError`, which is node's answer and the standard's rule
  /// rather than a gap here.
  ///
  /// A month-day is formatted only where the format's calendar is the value's
  /// own, and this value's is `iso8601` while every locale's is its own:
  /// `en-US` resolves to `gregory` and `th-TH` to `buddhist`, so the two never
  /// match. `{ calendar: "iso8601" }` is what makes it work in node and is the
  /// one calendar this build declines, for reasons `NEXT-ICU.md` has.
  toLocaleString(locales?: string): string {
    void locales;
    throw rangeError("Mismatched calendars.");
  }

  toJSON(): string {
    return this.toString();
  }

  valueOf(): number {
    throw noValueOf("PlainMonthDay");
  }
}

export function dateFrom(epochDay: number): PlainDate {
  const d = dateFromEpochDay(epochDay);
  return new PlainDate(d.year, d.month, d.day);
}

function fromDateFields(item: PlainDateLike, how: Overflow): PlainDate {
  if (item.year === undefined) {
    throw rangeError("a date needs a year");
  }
  const code = item.monthCode;
  const month = code === undefined ? checkMonth(item.month ?? 1, how) : monthFromCode(code);
  return new PlainDate(item.year, month, checkDay(item.year, month, item.day ?? 1, how));
}

function fromTimeFields(item: PlainTimeLike, how: Overflow): PlainTime {
  return new PlainTime(
    inRange(item.hour ?? 0, 23, "hour", how),
    inRange(item.minute ?? 0, 59, "minute", how),
    inRange(item.second ?? 0, 59, "second", how),
    inRange(item.millisecond ?? 0, 999, "millisecond", how),
    inRange(item.microsecond ?? 0, 999, "microsecond", how),
    inRange(item.nanosecond ?? 0, 999, "nanosecond", how),
  );
}

function timeFromNanosecondOfDay(total: number): PlainTime {
  const ns = floorMod(total, NS_PER_DAY);
  const sub = ns % 1000000000;
  const secs = (ns - sub) / 1000000000;
  return new PlainTime(
    Math.trunc(secs / 3600), Math.trunc(secs / 60) % 60, secs % 60,
    Math.trunc(sub / 1000000), Math.trunc(sub / 1000) % 1000, sub % 1000,
  );
}

/// A date out of a string, which always rejects.
///
/// `overflow` is about a property bag and not about text: node constrains
/// `{ month: 13 }` to December and refuses `"2026-13-01"`, and reading the
/// option here would have taken the second as well.
/// The moment an ISO date and time name, as an epoch day and a nanosecond of
/// day, with no `PlainDate` built in between.
///
/// `Instant.from` is what wants it, and the reason is a message. A text naming
/// a date one day past the end is an *instant* out of range and node says so;
/// reading it through `PlainDateTime.from` reports the date limits instead,
/// which are a day narrower and a different sentence for the same text.
export class IsoMoment {
  constructor(readonly epochDay: number, readonly nanosecondOfDay: number) {}
}

export function isoMoment(text: string): IsoMoment {
  const s = new Scan(text);
  const year = s.year();
  s.expect("-");
  const month = checkMonth(s.digits(2), "reject");
  s.expect("-");
  const day = checkDay(year, month, s.digits(2), "reject");
  let nanoseconds = 0;
  if (s.take("T") || s.take("t") || s.take(" ")) {
    nanoseconds = readTime(s).nanosecondOfDay;
  }
  s.end();
  return new IsoMoment(epochDayOf(year, month, day), nanoseconds);
}

function readDate(s: Scan): PlainDate {
  const year = s.year();
  s.expect("-");
  const month = checkMonth(s.digits(2), "reject");
  s.expect("-");
  return new PlainDate(year, month, checkDay(year, month, s.digits(2), "reject"));
}

function readTime(s: Scan): PlainTime {
  const hour = inRange(s.digits(2), 23, "hour", "reject");
  let minute = 0;
  let second = 0;
  let nanos = 0;
  if (s.take(":")) {
    minute = inRange(s.digits(2), 59, "minute", "reject");
    if (s.take(":")) {
      // The one value text may carry that a clock cannot hold. A leap second
      // is written `:60` and read as the last second of the minute, which is
      // what node does and what makes this the only field a string constrains.
      second = inRange(s.digits(2), 60, "second", "reject");
      if (second === 60) {
        second = 59;
      }
      nanos = s.fraction();
    }
  }
  return new PlainTime(hour, minute, second, Math.trunc(nanos / 1000000),
    Math.trunc(nanos / 1000) % 1000, nanos % 1000);
}

/// The same walk with the clock part folded in, which is what a date-only
/// addition does with an hour: 25 of them are a day and an hour, and the hour
/// has nowhere to go on a date.
function shiftDay(date: PlainDate, amount: Duration, sign: number, how: Overflow): PlainDate {
  const moved = shiftDate(date, amount, sign, how);
  return dateFrom(
    checkEpochDays(moved.epochDay + sign * Math.trunc(clockPart(amount) / NS_PER_DAY)),
  );
}

function asDuration(amount: Duration | DurationLike | string): Duration {
  return amount instanceof Duration ? amount : Duration.from(amount as string | DurationLike);
}

/// The clock half of a duration as nanoseconds, days and above left out.
///
/// Days are a calendar unit here even though they are 24 hours: `add` moves
/// the date by them and the clock by what is under them, and counting a day
/// in both halves moved the date twice.
function clockPart(d: Duration): number {
  return (d.hours * 60 + d.minutes) * 60000000000
    + d.seconds * 1000000000 + d.milliseconds * 1000000 + d.microseconds * 1000 + d.nanoseconds;
}

/// The same with the days folded in, which is what a time of day wraps by.
function timePart(d: Duration): number {
  return d.days * NS_PER_DAY + clockPart(d);
}

/// The calendar half of an addition: years and months walk the calendar, and
/// weeks and days are counted after the walk.
///
/// The order is the specification's and it is observable: adding a month to
/// the 31st and then a day is not the same date as adding a day and then a
/// month, so a duration carrying both is not two additions the caller may
/// reorder.
export function shiftDate(date: PlainDate, amount: Duration, sign: number, how: Overflow): PlainDate {
  const months = sign * (amount.years * 12 + amount.months);
  const total = (date.year * 12 + date.month - 1) + months;
  const year = floorDiv(total, 12);
  const month = floorMod(total, 12) + 1;
  const moved = new PlainDate(year, month, checkDay(year, month, date.day, how));
  return dateFrom(checkEpochDays(moved.epochDay + sign * (amount.weeks * 7 + amount.days)));
}

/// The difference between two dates, in the largest unit asked for.
///
/// Years and months are counted by walking the calendar rather than by
/// dividing: the answer to "how long from 31 January to 1 March" is one month
/// and one day, and no number of days says that.
export function dateDifference(from: PlainDate, to: PlainDate, largest: string): Duration {
  if (largest === "day" || largest === "days") {
    return new Duration(0, 0, 0, to.epochDay - from.epochDay);
  }
  if (largest === "week" || largest === "weeks") {
    const days = to.epochDay - from.epochDay;
    const sign = days < 0 ? -1 : 1;
    return new Duration(0, 0, sign * Math.trunc(Math.abs(days) / 7), sign * (Math.abs(days) % 7));
  }
  if (largest !== "year" && largest !== "years" && largest !== "month" && largest !== "months") {
    // Hours and below are a length of time rather than a walk over the
    // calendar, so a date difference in one of them is the day count converted.
    return new Duration(0, 0, 0, to.epochDay - from.epochDay).round({ largestUnit: asTimeUnit(largest) });
  }
  const sign = PlainDate.compare(to, from);
  if (sign === 0) {
    return new Duration();
  }
  // The walk starts at `from` and goes towards `to`, in that direction and
  // not always forwards. It matters because a month is constrained to the
  // month it lands in: from 31 December back to 3 September is three months
  // to 30 September and then 27 days, and measuring it forwards from
  // September instead lands on 3 December and answers 28.
  //
  // Whether a month too many has been counted is asked of the *unconstrained*
  // landing, which is the specification's `ISODateSurpasses` and is not the
  // same question as where the date ends up. A year from 29 February lands on
  // an unconstrained 29 February that the calendar has not got, and that is
  // past 28 February: node answers eleven months and thirty days, and asking
  // the constrained date would have answered a year.
  let months = (to.year * 12 + to.month) - (from.year * 12 + from.month);
  if (months !== 0 && surpasses(sign, from, months, to)) {
    months -= sign;
  }
  const walked = shiftDate(from, new Duration(0, months), 1, "constrain");
  const days = to.epochDay - walked.epochDay;
  const years = largest === "year" || largest === "years" ? Math.trunc(months / 12) : 0;
  return new Duration(years, months - years * 12, 0, days);
}

/// Whether `from` moved by `months` lands past `to`, with the day left where
/// it was rather than brought inside the month it landed in.
function surpasses(sign: number, from: PlainDate, months: number, to: PlainDate): boolean {
  const total = (from.year * 12 + from.month - 1) + months;
  const year = floorDiv(total, 12);
  const month = floorMod(total, 12) + 1;
  const c = year !== to.year
    ? (year < to.year ? -1 : 1)
    : month !== to.month
      ? (month < to.month ? -1 : 1)
      : from.day < to.day ? -1 : from.day > to.day ? 1 : 0;
  return sign * c > 0;
}

function timeDifference(from: PlainTime, to: PlainTime, largest: string): Duration {
  const ns = to.nanosecondOfDay - from.nanosecondOfDay;
  return new Duration(0, 0, 0, 0, 0, 0, 0, 0, 0, ns).round({ largestUnit: asTimeUnit(largest) });
}

function dateTimeDifference(from: PlainDateTime, to: PlainDateTime, largest: string): Duration {
  if (largest === "year" || largest === "years" || largest === "month" || largest === "months"
    || largest === "week" || largest === "weeks") {
    // The calendar part is measured between the two dates, with the clock
    // borrowing a day where the later time is earlier in the day.
    let end = to.toPlainDate();
    let ns = to.toPlainTime().nanosecondOfDay - from.toPlainTime().nanosecondOfDay;
    const sign = PlainDateTime.compare(from, to);
    if (sign < 0 && ns < 0) {
      end = dateFrom(end.epochDay - 1);
      ns += NS_PER_DAY;
    } else if (sign > 0 && ns > 0) {
      end = dateFrom(end.epochDay + 1);
      ns -= NS_PER_DAY;
    }
    const cal = dateDifference(from.toPlainDate(), end, largest);
    const rest = new Duration(0, 0, 0, 0, 0, 0, 0, 0, 0, ns).round({ largestUnit: "hours" });
    return cal.with({
      hours: rest.hours, minutes: rest.minutes, seconds: rest.seconds,
      milliseconds: rest.milliseconds, microseconds: rest.microseconds,
      nanoseconds: rest.nanoseconds,
    });
  }
  const days = to.toPlainDate().epochDay - from.toPlainDate().epochDay;
  const ns = to.toPlainTime().nanosecondOfDay - from.toPlainTime().nanosecondOfDay;
  return new Duration(0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
    .with({ days, nanoseconds: 0 })
    .add(new Duration(0, 0, 0, 0, 0, 0, 0, 0, 0, ns))
    .round({ largestUnit: asTimeUnit(largest) });
}
