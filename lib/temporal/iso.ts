// The ISO 8601 calendar, as arithmetic over a day number.
//
// Everything the plain types do reduces to two functions: the day number a
// year, month and day name, and the year, month and day a day number names.
// They are Howard Hinnant's `days_from_civil` and `civil_from_days`, which are
// exact for every year a double can hold a day number for and have no table
// and no loop. A month length or a leap year then falls out of them rather
// than being asked separately, so there is one place a calendar rule lives.
//
// `Temporal` is the only calendar here. The specification allows others and
// every one of them is a data table; `calendarId` answers `"iso8601"` and
// `withCalendar` is not built, which is the ISO-only half said out loud rather
// than a calendar that quietly is not the one asked for.

/// The days from 1970-01-01 to this date, negative before it.
export function epochDayOf(year: number, month: number, day: number): number {
  const y = month <= 2 ? year - 1 : year;
  const era = Math.trunc((y >= 0 ? y : y - 399) / 400);
  const yoe = y - era * 400;
  const doy = Math.trunc((153 * (month + (month > 2 ? -3 : 9)) + 2) / 5) + day - 1;
  const doe = yoe * 365 + Math.trunc(yoe / 4) - Math.trunc(yoe / 100) + doy;
  return era * 146097 + doe - 719468;
}

/// The year, month and day a day number names, packed as three numbers.
///
/// A class rather than three functions over the same arithmetic: the walk
/// costs the same whichever field is wanted, so asking for one of them three
/// times would run it three times.
export class IsoDate {
  constructor(readonly year: number, readonly month: number, readonly day: number) {}
}

export function dateFromEpochDay(epochDay: number): IsoDate {
  const z = epochDay + 719468;
  const era = Math.floor(z / 146097);
  const doe = z - era * 146097;
  const yoe = Math.trunc(
    (doe - Math.trunc(doe / 1460) + Math.trunc(doe / 36524) - Math.trunc(doe / 146096)) / 365,
  );
  const y = yoe + era * 400;
  const doy = doe - (365 * yoe + Math.trunc(yoe / 4) - Math.trunc(yoe / 100));
  const mp = Math.trunc((5 * doy + 2) / 153);
  const d = doy - Math.trunc((153 * mp + 2) / 5) + 1;
  const m = mp + (mp < 10 ? 3 : -9);
  return new IsoDate(m <= 2 ? y + 1 : y, m, d);
}

export function isLeapYear(year: number): boolean {
  return year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
}

export function daysInMonthOf(year: number, month: number): number {
  if (month === 2) {
    return isLeapYear(year) ? 29 : 28;
  }
  return month === 4 || month === 6 || month === 9 || month === 11 ? 30 : 31;
}

export function daysInYearOf(year: number): number {
  return isLeapYear(year) ? 366 : 365;
}

/// Monday is 1 and Sunday is 7, which is the ISO numbering and not `Date`'s.
export function dayOfWeekOf(epochDay: number): number {
  return floorMod(epochDay + 3, 7) + 1;
}

export function dayOfYearOf(year: number, month: number, day: number): number {
  return epochDayOf(year, month, day) - epochDayOf(year, 1, 1) + 1;
}

/// The ISO week a date falls in, and the year that week belongs to.
///
/// A week belongs to the year holding its Thursday, so the first days of
/// January can be week 52 or 53 of the year before and the last days of
/// December can be week 1 of the year after. Both are what `yearOfWeek`
/// answers, which is why the two are computed together.
export class IsoWeek {
  constructor(readonly week: number, readonly year: number) {}
}

export function weekOfYearOf(year: number, month: number, day: number): IsoWeek {
  const day0 = epochDayOf(year, month, day);
  // The Thursday of this date's week decides which year the week is in.
  const thursday = day0 + (4 - dayOfWeekOf(day0));
  const weekYear = dateFromEpochDay(thursday).year;
  const first = epochDayOf(weekYear, 1, 1);
  return new IsoWeek(Math.trunc((thursday - first) / 7) + 1, weekYear);
}

/// The remainder with the sign of the divisor, which is what a calendar wants
/// and what `%` does not give: `-1 % 12` is `-1` and this is `11`.
export function floorMod(a: number, b: number): number {
  const r = a % b;
  return r !== 0 && r < 0 !== b < 0 ? r + b : r;
}

export function floorDiv(a: number, b: number): number {
  return Math.floor(a / b);
}

/// A `RangeError` by name, which is what every rejection in this surface is.
///
/// The class is the program's own `Error` with its `name` set, which is the
/// choice `JSON.parse` makes for a `SyntaxError` and the one
/// `SuppressedError` makes: `RangeError` is not a class this compiler can
/// construct, and what a program can observe of one is its `name`, its
/// `message` and that it is an `Error`.
export class TemporalRangeError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "RangeError";
  }
}

export function rangeError(message: string): TemporalRangeError {
  return new TemporalRangeError(message);
}

/// What this surface can represent, which is a `Date`'s span with a day of
/// slack either side of it.
///
/// A `Date` covers 10^8 days from the epoch, and every value here has to name
/// a moment one of those could. The slack is what makes a `PlainDate` at the
/// edge readable in a zone west of UTC: the day either side is allowed so
/// that the *instant* it becomes is still inside the range, which is why the
/// two limits are not symmetric.
///
/// node checks this in four places with four messages, and which one a program
/// sees is observable, so all four are here rather than one:
///
/// - a date outside the span says the date is not within the limits;
/// - a date-time whose instant is outside says the date-time is not;
/// - date arithmetic that ran off the end says the epoch days are;
/// - a `PlainYearMonth` says only that it exceeded the range, its own bound
///   being on the year and month rather than on a day.
export const MAX_EPOCH_DAY = 100000000;
export const MIN_EPOCH_DAY = -100000001;
export const MAX_EPOCH_NS = 8640000000000000000000n;
const NS_PER_DAY = 86400000000000n;

/// A date is in range where noon on it is, which is what gives the lower end
/// its extra day.
///
/// The year decides it except in the two years the limits fall in, so the
/// common case is one comparison rather than a walk to the epoch day. Every
/// `PlainDate` and `PlainDateTime` this surface builds goes through here, and
/// `epochDayOf` on each of them was a measurable cost for a check that cannot
/// fire.
export function checkDate(year: number, month: number, day: number): void {
  if (year > -271821 && year < 275760) {
    return;
  }
  const epochDay = epochDayOf(year, month, day);
  if (epochDay < MIN_EPOCH_DAY || epochDay > MAX_EPOCH_DAY) {
    throw rangeError("Temporal error: Date is not within ISO date time limits.");
  }
}

/// The finer check the date one cannot make, for a date it has already
/// passed.
///
/// One date-time in the whole span fails it: midnight on the earliest date is
/// exactly the limit and the limit is outside, while every later reading of
/// that day is inside. The top end has no such case, a date one day short of
/// the limit having every time of day inside it. So this is a comparison
/// rather than the multiplication the rule is written as, which matters
/// because every `PlainDateTime` this surface builds goes through it.
export function checkDateTime(
  year: number,
  month: number,
  day: number,
  nanosecondOfDay: number,
): void {
  if (year !== -271821 || nanosecondOfDay !== 0) {
    return;
  }
  if (epochDayOf(year, month, day) === MIN_EPOCH_DAY) {
    throw rangeError("Temporal error: IsoDateTime not within a valid range.");
  }
}

/// Date arithmetic that ran off the end, which node reports before the date it
/// would have made is built.
///
/// A day either side of the widest a date may be, and symmetric where the date
/// limits are not: this is a count rather than a date, so nothing about a zone
/// offset applies to it. A day one past the end is *not* caught here, which is
/// why `.add({ days: 1 })` on the last date reports the date limits and
/// `.add({ days: 2 })` reports these.
export function checkEpochDays(epochDay: number): number {
  if (Math.abs(epochDay) > MAX_EPOCH_DAY + 1) {
    throw rangeError("Temporal error: epoch days exceed maximum range.");
  }
  return epochDay;
}

function offEpoch(nanoseconds: bigint): boolean {
  return nanoseconds < -MAX_EPOCH_NS || nanoseconds > MAX_EPOCH_NS;
}

/// A nanosecond count a constructor was handed, which node reports as a count.
export function checkNanoseconds(nanoseconds: bigint): bigint {
  if (offEpoch(nanoseconds)) {
    throw rangeError("Temporal error: Nanoseconds out of range.");
  }
  return nanoseconds;
}

/// The same limit for an instant a member computed, which node reports as an
/// instant rather than as a count. Which of the two messages a program sees is
/// observable, so the split is here rather than one check for both.
export function checkInstant(nanoseconds: bigint): bigint {
  if (offEpoch(nanoseconds)) {
    throw rangeError(
      "Temporal error: Instant nanoseconds are not within a valid epoch range.",
    );
  }
  return nanoseconds;
}

/// A wall clock resolved through a zone, where the offset can carry the
/// instant past the end of the *day* range before it is past the end of the
/// nanosecond one, and node says so in its own words.
export function checkResolved(nanoseconds: bigint): bigint {
  const day = nanoseconds / NS_PER_DAY;
  const floored = nanoseconds < 0n && day * NS_PER_DAY !== nanoseconds ? day - 1n : day;
  if (floored < BigInt(MIN_EPOCH_DAY) || floored > BigInt(MAX_EPOCH_DAY + 1)) {
    throw rangeError("Temporal error: Not in a valid ISO day range.");
  }
  return checkInstant(nanoseconds);
}

/// A `TypeError` by name, which is the other one this surface throws.
///
/// `valueOf` is the whole of it. A `Temporal` value has no numeric form and
/// comparing two with `<` would silently answer about their addresses, so
/// every class here refuses rather than answering, and node refuses with a
/// `TypeError` rather than a `RangeError`.
export class TemporalTypeError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "TypeError";
  }
}

export function typeError(message: string): TemporalTypeError {
  return new TemporalTypeError(message);
}

export function noValueOf(what: string): TemporalTypeError {
  return new TemporalTypeError(
    "Do not use Temporal." + what + ".prototype.valueOf; use Temporal." + what
      + ".prototype.compare for comparison.",
  );
}

export function pad(value: number, width: number): string {
  return String(value).padStart(width, "0");
}

/// A year as ISO writes it: four digits inside 0..9999 and a signed six
/// outside, which is the one place the format is not fixed width.
export function padYear(year: number): string {
  if (year >= 0 && year <= 9999) {
    return pad(year, 4);
  }
  return (year < 0 ? "-" : "+") + pad(Math.abs(year), 6);
}

/// The fractional second ISO writes after the whole one: nothing at all where
/// there is none, and otherwise as few digits as say the value.
///
/// Trailing zeros go, which is what `fractionalSecondDigits: "auto"` means and
/// is the default everywhere in this surface: half a second is `.5` and not
/// `.500`.
export function fraction(millisecond: number, microsecond: number, nanosecond: number): string {
  return subsecond(millisecond * 1000000 + microsecond * 1000 + nanosecond);
}

export function subsecond(nanoseconds: number): string {
  if (nanoseconds === 0) {
    return "";
  }
  let digits = pad(nanoseconds, 9);
  while (digits.endsWith("0")) {
    digits = digits.slice(0, digits.length - 1);
  }
  return "." + digits;
}
