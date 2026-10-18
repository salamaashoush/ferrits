// The IANA time zone database, read from the files every Unix already has.
//
// RFC 8536 is the format: a header, a sorted array of transition instants, a
// table of the offsets they switch between, and a POSIX `TZ` string for the
// times past the last one. A lookup is a binary search and everything else is
// arithmetic, so a `ZonedDateTime` costs a page of a mapped file and no
// library at all.
//
// **This is not ICU4X, and that was measured rather than assumed.**
// `ZoneNameTimestamp` there is quarter-hours since the epoch and says so: the
// table exists to resolve a zone's *name*, not its offset. 963 of tzdata
// 2026c's 221,085 transitions do not land on a quarter hour, 185 of them since
// 1970: `America/Goose_Bay` changed at a minute past the hour through the
// 1980s and `Africa/Monrovia` at 00:44:30. Rounding those would answer a
// different offset than node does, silently, for an hour either side of each.
//
// **The version has to be node's.** node bundles its own copy of the database
// through ICU and this reads `/usr/share/zoneinfo`, so the two agree only
// while the machine is up to date. `process.versions.tz` says which node has
// and `/usr/share/zoneinfo/tzdata.zi` names the one on disk; both are 2026c
// here. A zone whose rules changed between two releases is where they would
// part, which is why `ROADMAP.md` carries it as a named divergence.

import { readdirSync, readFileSync } from "node:fs";
import {
  dateFromEpochDay, epochDayOf, floorDiv, floorMod, isLeapYear, pad, rangeError,
} from "./iso.ts";

const ZONEINFO = "/usr/share/zoneinfo/";
const SECONDS_PER_DAY = 86400;

/// The two directories under `zoneinfo` that are not zones but second copies
/// of all of them, and the two files that are TZif and still not a zone.
/// `Factory` is IANA's placeholder for an unconfigured system and `posixrules`
/// is a template `localtime`; node has neither, because CLDR's list has
/// neither, and everything else here is decided by whether the file parses.
const NOT_ZONES = ["posix", "right", "Factory", "posixrules"];

/// A parsed zone: the transitions, what they switch between, and the rule for
/// after the last one.
///
/// The three type arrays are indexed together, and `kinds[i]` is the type in
/// effect from `times[i]` until `times[i + 1]`.
export class Zone {
  constructor(
    readonly id: string,
    readonly times: number[],
    readonly kinds: number[],
    readonly offsets: number[],
    readonly initial: number,
    readonly rule: Rule | undefined,
  ) {}

  /// The offset in effect at an instant, in seconds east of UTC.
  offsetAt(epochSeconds: number): number {
    const n = this.times.length;
    if (this.rule !== undefined && (n === 0 || epochSeconds >= this.times[n - 1]!)) {
      return this.rule.offsetAt(epochSeconds);
    }
    if (n === 0 || epochSeconds < this.times[0]!) {
      return this.offsets[this.initial]!;
    }
    return this.offsets[this.kinds[lastAtOrBefore(this.times, epochSeconds)]!]!;
  }

  /// The instants a wall-clock reading could name, in ascending order.
  ///
  /// Two where an hour repeats, none where one is skipped, one everywhere
  /// else. The candidates are the offsets a day either side, which is the
  /// widest a transition moves a clock; an offset only counts if the instant
  /// it produces is one the zone answers that same offset for, which is what
  /// rules out the reading that fell in the gap.
  possibleFor(localSeconds: number): number[] {
    const before = this.offsetAt(localSeconds - SECONDS_PER_DAY);
    const after = this.offsetAt(localSeconds + SECONDS_PER_DAY);
    const out: number[] = [];
    const first = localSeconds - before;
    if (this.offsetAt(first) === before) {
      out.push(first);
    }
    if (after !== before) {
      const second = localSeconds - after;
      if (this.offsetAt(second) === after) {
        out.push(second);
      }
    }
    if (out.length === 2 && out[0]! > out[1]!) {
      return [out[1]!, out[0]!];
    }
    return out;
  }

  /// The first transition strictly after an instant, or `undefined` where the
  /// zone has no more.
  nextTransition(epochSeconds: number): number | undefined {
    for (let i = 0; i < this.times.length; i++) {
      if (this.times[i]! > epochSeconds) {
        return this.times[i]!;
      }
    }
    if (this.rule === undefined) {
      return undefined;
    }
    return this.rule.nextAfter(epochSeconds);
  }

  /// The last transition strictly before an instant, or `undefined` where the
  /// zone has none: every reading before the first one is the same offset.
  previousTransition(epochSeconds: number): number | undefined {
    if (this.rule !== undefined) {
      const byRule = this.rule.lastBefore(epochSeconds);
      const n = this.times.length;
      if (byRule !== undefined && (n === 0 || byRule > this.times[n - 1]!)) {
        return byRule;
      }
    }
    for (let i = this.times.length - 1; i >= 0; i--) {
      if (this.times[i]! < epochSeconds) {
        return this.times[i]!;
      }
    }
    return undefined;
  }
}

/// The last index whose time is at or before the target, which the caller has
/// already established exists.
function lastAtOrBefore(times: number[], target: number): number {
  let low = 0;
  let high = times.length - 1;
  while (low < high) {
    const mid = low + Math.ceil((high - low) / 2);
    if (times[mid]! <= target) {
      low = mid;
    } else {
      high = mid - 1;
    }
  }
  return low;
}

/// One of the two dates a POSIX rule switches on.
///
/// Three spellings, all of them in `tzdata`: `Mm.w.d` is the `w`th `d`-day of
/// month `m` and `w` of 5 means the last one, `Jn` counts days from 1 skipping
/// 29 February, and a bare `n` counts them from 0 without skipping it.
class RuleDate {
  constructor(
    readonly form: string,
    readonly month: number,
    readonly week: number,
    readonly weekday: number,
    readonly second: number,
  ) {}

  /// The local wall-clock second this rule names in a year, as a count from
  /// the epoch with no offset applied.
  localIn(year: number): number {
    let day: number;
    if (this.form === "M") {
      const first = epochDayOf(year, this.month, 1);
      // Monday is 1 in `dayOfWeekOf` and Sunday is 0 in a POSIX rule.
      const shift = floorMod(this.weekday - (floorMod(first + 3, 7) + 1), 7);
      day = first + shift + (this.week - 1) * 7;
      const next = this.month === 12 ? epochDayOf(year + 1, 1, 1) : epochDayOf(year, this.month + 1, 1);
      while (day >= next) {
        day -= 7;
      }
    } else if (this.form === "J") {
      // `Jn` never counts 29 February, so a day numbered past it in a leap
      // year is one further along than the count says.
      const leap = this.month > 59 && isLeapYear(year) ? 1 : 0;
      day = epochDayOf(year, 1, 1) + this.month - 1 + leap;
    } else {
      day = epochDayOf(year, 1, 1) + this.month;
    }
    return day * SECONDS_PER_DAY + this.second;
  }
}

/// The `TZ` string after the last transition, which is how a zone says what it
/// will keep doing.
class Rule {
  constructor(
    readonly standard: number,
    readonly daylight: number,
    readonly start: RuleDate | undefined,
    readonly end: RuleDate | undefined,
  ) {}

  offsetAt(epochSeconds: number): number {
    if (this.start === undefined || this.end === undefined) {
      return this.standard;
    }
    // The window starts a year before this instant, so one of its events is
    // always at or before it and the last of those is the state it is in.
    const events = this.around(epochSeconds);
    let offset = this.standard;
    for (let i = 0; i < events.length; i++) {
      if (events[i]!.at <= epochSeconds) {
        offset = events[i]!.saving ? this.daylight : this.standard;
      }
    }
    return offset;
  }

  nextAfter(epochSeconds: number): number | undefined {
    if (this.start === undefined || this.end === undefined) {
      return undefined;
    }
    const events = this.around(epochSeconds);
    for (let i = 0; i < events.length; i++) {
      if (events[i]!.at > epochSeconds) {
        return events[i]!.at;
      }
    }
    return undefined;
  }

  lastBefore(epochSeconds: number): number | undefined {
    if (this.start === undefined || this.end === undefined) {
      return undefined;
    }
    const events = this.around(epochSeconds);
    let out: number | undefined;
    for (let i = 0; i < events.length; i++) {
      if (events[i]!.at < epochSeconds) {
        out = events[i]!.at;
      }
    }
    return out;
  }

  /// Every switch this rule makes in the three years around an instant, in
  /// order. Three because a rule's two dates can fall either side of a new
  /// year and the answer for the first of January is in the year before it.
  private around(epochSeconds: number): Event[] {
    const year = dateFromEpochDay(floorDiv(epochSeconds, SECONDS_PER_DAY)).year;
    const out: Event[] = [];
    for (let y = year - 1; y <= year + 1; y++) {
      // A `TZ` string names its dates in the wall clock in effect just before
      // each switch: standard time going into daylight and daylight coming
      // out of it.
      out.push(new Event(this.start!.localIn(y) - this.standard, true));
      out.push(new Event(this.end!.localIn(y) - this.daylight, false));
    }
    out.sort((a, b) => a.at - b.at);
    return out;
  }
}

class Event {
  constructor(readonly at: number, readonly saving: boolean) {}
}

/// A parsed zone per identifier, because a program asking for one asks
/// repeatedly and the file does not change while it runs.
const cache = new Map<string, Zone>();

export function zoneOf(id: string): Zone {
  const found = cache.get(id);
  if (found !== undefined) {
    return found;
  }
  const zone = load(id);
  cache.set(id, zone);
  return zone;
}

/// The identifier as this project spells it, which is IANA's own spelling for
/// a name and `±HH:MM` for an offset.
///
/// A name matches case-insensitively and comes back in the case the database
/// writes it, which is what node does: `america/new_york` is
/// `America/New_York` and `Asia/Calcutta` stays itself, a link being an
/// identifier of its own rather than a spelling of the zone it points at.
export function canonicalZoneId(id: string): string {
  const known = spellings.get(id);
  if (known !== undefined) {
    return known;
  }
  const offset = readOffsetId(id);
  const named = offset !== undefined ? offset : spellingOf(id);
  if (named === undefined) {
    throw rangeError("`" + id + "` is not a time zone this machine has");
  }
  spellings.set(id, named);
  return named;
}

/// What each identifier a program wrote turned out to name, because settling
/// one costs a directory read and a program writes the same one repeatedly.
const spellings = new Map<string, string>();

/// An identifier that is a fixed offset rather than a name, normalised.
///
/// Minute precision and no further: node refuses `+05:30:00` for the same
/// reason the ISO grammar does, an identifier being a name rather than an
/// arithmetic expression.
function readOffsetId(id: string): string | undefined {
  const sign = id.charAt(0);
  if (sign !== "+" && sign !== "-") {
    return undefined;
  }
  const rest = id.slice(1);
  const parts = rest.indexOf(":") >= 0 ? rest.split(":") : [rest.slice(0, 2), rest.slice(2)];
  if (parts.length > 2) {
    throw rangeError("`" + id + "` is an offset of more than minute precision");
  }
  const hours = Number(parts[0]!);
  const minutes = parts.length > 1 && parts[1]! !== "" ? Number(parts[1]!) : 0;
  if (
    parts[0]!.length !== 2 || !Number.isInteger(hours) || !Number.isInteger(minutes)
    || hours > 23 || minutes > 59 || hours < 0 || minutes < 0
  ) {
    throw rangeError("`" + id + "` is not a time zone this machine has");
  }
  if (hours === 0 && minutes === 0) {
    return "+00:00";
  }
  return sign + pad(hours, 2) + ":" + pad(minutes, 2);
}

/// A fixed-offset zone, which has no transitions and no rule.
function offsetZone(id: string): Zone {
  const sign = id.charAt(0) === "-" ? -1 : 1;
  const seconds = sign * (Number(id.slice(1, 3)) * 3600 + Number(id.slice(4, 6)) * 60);
  return new Zone(id, [], [], [seconds], 0, undefined);
}

/// Where a name lives under `zoneinfo`, in the database's own spelling.
///
/// The written spelling is tried first, which is nearly every call and costs
/// one `stat`. Only a name that is not there is matched a component at a time
/// against the directory, which is what makes the search case-insensitive
/// without listing the database to answer `America/New_York`.
///
/// A filesystem that ignores case, which is macOS's, finds every spelling on
/// the first try, so a hit is believed only where the same name with its case
/// flipped is not there too.
function spellingOf(id: string): string | undefined {
  const parts = id.split("/");
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i]!;
    if (part === "" || part.indexOf(".") >= 0 || NOT_ZONES.indexOf(part) >= 0) {
      return undefined;
    }
  }
  if (isTzif(ZONEINFO + id)) {
    const upper = id.toUpperCase();
    if (!isTzif(ZONEINFO + (upper === id ? id.toLowerCase() : upper))) {
      return id;
    }
  }
  let at = ZONEINFO;
  let out = "";
  for (let i = 0; i < parts.length; i++) {
    const found = matchCase(at, parts[i]!);
    if (found === undefined) {
      return undefined;
    }
    at = at + found + "/";
    out = out === "" ? found : out + "/" + found;
  }
  return isTzif(ZONEINFO + out) ? out : undefined;
}

function matchCase(directory: string, name: string): string | undefined {
  let entries: string[];
  try {
    entries = readdirSync(directory);
  } catch {
    return undefined;
  }
  const wanted = name.toLowerCase();
  for (let i = 0; i < entries.length; i++) {
    if (entries[i]!.toLowerCase() === wanted) {
      return entries[i]!;
    }
  }
  return undefined;
}

function isTzif(path: string): boolean {
  try {
    const head = readFileSync(path).subarray(0, 4);
    return head.length === 4 && head.toString("latin1") === "TZif";
  } catch {
    return false;
  }
}

function load(id: string): Zone {
  if (id.charAt(0) === "+" || id.charAt(0) === "-") {
    return offsetZone(id);
  }
  return parse(id, readFileSync(ZONEINFO + id));
}

/// RFC 8536. Two data blocks where the header says version 2 or above, the
/// second holding the same thing with 64-bit instants, and a `TZ` string after
/// it. The first block is skipped rather than read: it stops in 2038 and the
/// second is what a program asking about 2100 needs.
function parse(id: string, file: Buffer): Zone {
  const version = file.readUInt8(4);
  let at = 0;
  if (version !== 0) {
    at = skipBlock(file, 0, 4);
    at = at + 44;
  } else {
    at = 44;
  }
  const head = at - 44;
  const isutcnt = file.readUInt32BE(head + 20);
  const isstdcnt = file.readUInt32BE(head + 24);
  const leapcnt = file.readUInt32BE(head + 28);
  const timecnt = file.readUInt32BE(head + 32);
  const typecnt = file.readUInt32BE(head + 36);
  const charcnt = file.readUInt32BE(head + 40);
  const wide = version === 0 ? 4 : 8;

  const written: number[] = [];
  for (let i = 0; i < timecnt; i++) {
    written.push(
      wide === 4
        ? file.readInt32BE(at + i * 4)
        : Number(file.readBigInt64BE(at + i * 8)),
    );
  }
  at += timecnt * wide;
  const types: number[] = [];
  for (let i = 0; i < timecnt; i++) {
    types.push(file.readUInt8(at + i));
  }
  at += timecnt;
  const offsets: number[] = [];
  const savings: boolean[] = [];
  for (let i = 0; i < typecnt; i++) {
    offsets.push(file.readInt32BE(at + i * 6));
    savings.push(file.readUInt8(at + i * 6 + 4) !== 0);
  }
  at += typecnt * 6;
  at += charcnt + leapcnt * (wide + 4) + isstdcnt + isutcnt;

  // A transition this file writes that leaves the offset alone is not one a
  // program can observe: the two types differ by their abbreviation or by
  // whether the standard calls the result daylight saving, and neither is
  // anything `ZonedDateTime` answers. Dropping them here is what makes
  // `getTimeZoneTransition` agree with node, which reports a change of offset
  // and nothing else. `Africa/Algiers` in 1977 and `Africa/Tripoli` in 1997
  // are two of the twenty-odd in tzdata 2026c.
  const initial = firstStandard(savings);
  const times: number[] = [];
  const kinds: number[] = [];
  let held = offsets[initial]!;
  for (let i = 0; i < written.length; i++) {
    if (offsets[types[i]!]! !== held) {
      times.push(written[i]!);
      kinds.push(types[i]!);
      held = offsets[types[i]!]!;
    }
  }

  return new Zone(id, times, kinds, offsets, initial, footer(file, at, wide));
}

/// The type a reading before the first transition gets, which RFC 8536 says is
/// the first one that is not daylight saving and type 0 where every one of
/// them is.
function firstStandard(savings: boolean[]): number {
  for (let i = 0; i < savings.length; i++) {
    if (!savings[i]!) {
      return i;
    }
  }
  return 0;
}

function skipBlock(file: Buffer, head: number, wide: number): number {
  const isutcnt = file.readUInt32BE(head + 20);
  const isstdcnt = file.readUInt32BE(head + 24);
  const leapcnt = file.readUInt32BE(head + 28);
  const timecnt = file.readUInt32BE(head + 32);
  const typecnt = file.readUInt32BE(head + 36);
  const charcnt = file.readUInt32BE(head + 40);
  return head + 44 + timecnt * (wide + 1) + typecnt * 6 + charcnt
    + leapcnt * (wide + 4) + isstdcnt + isutcnt;
}

/// The `TZ` string between the two newlines that close a version 2 file.
function footer(file: Buffer, at: number, wide: number): Rule | undefined {
  if (wide === 4 || at >= file.length) {
    return undefined;
  }
  const text = file.subarray(at, file.length).toString("latin1").trim();
  return text === "" ? undefined : readRule(text);
}

/// A POSIX `TZ` string: two names with an offset each and the two dates the
/// zone switches between them.
///
/// The offsets are written west-positive, which is the opposite sign to
/// everything else here, so each is negated as it is read.
function readRule(text: string): Rule | undefined {
  const scan = new Cursor(text);
  scan.name();
  const standard = -scan.offset();
  if (scan.done()) {
    return new Rule(standard, standard, undefined, undefined);
  }
  scan.name();
  // A daylight name with no offset after it means one hour, which is what
  // `EST5EDT` leaves unwritten.
  const daylight = scan.peek() === "," ? standard + 3600 : -scan.offset();
  if (scan.peek() !== ",") {
    return new Rule(standard, daylight, undefined, undefined);
  }
  scan.take(",");
  const start = scan.date();
  scan.take(",");
  const end = scan.date();
  // A rule whose two offsets are the same switches nothing, however it is
  // written, so it has no transitions either.
  if (daylight === standard) {
    return new Rule(standard, standard, undefined, undefined);
  }
  return new Rule(standard, daylight, start, end);
}

class Cursor {
  private at = 0;

  constructor(private readonly text: string) {}

  done(): boolean {
    return this.at >= this.text.length;
  }

  peek(): string {
    return this.at < this.text.length ? this.text.charAt(this.at) : "";
  }

  take(what: string): void {
    if (this.peek() === what) {
      this.at += 1;
    }
  }

  /// An abbreviation, which is letters or anything at all inside angles.
  name(): void {
    if (this.peek() === "<") {
      while (!this.done() && this.peek() !== ">") {
        this.at += 1;
      }
      this.at += 1;
      return;
    }
    while (!this.done() && isAlpha(this.peek())) {
      this.at += 1;
    }
  }

  /// `[+|-]hh[:mm[:ss]]`, in seconds and with the sign the string wrote.
  offset(): number {
    let sign = 1;
    if (this.peek() === "-") {
      sign = -1;
      this.at += 1;
    } else if (this.peek() === "+") {
      this.at += 1;
    }
    let total = this.number() * 3600;
    if (this.peek() === ":") {
      this.at += 1;
      total += this.number() * 60;
      if (this.peek() === ":") {
        this.at += 1;
        total += this.number();
      }
    }
    return sign * total;
  }

  number(): number {
    const from = this.at;
    while (!this.done() && this.peek() >= "0" && this.peek() <= "9") {
      this.at += 1;
    }
    return Number(this.text.slice(from, this.at));
  }

  /// `Mm.w.d`, `Jn` or `n`, each with an optional `/time` after it. Two in the
  /// morning is what a rule means when it does not say.
  date(): RuleDate {
    let form = "n";
    let month = 0;
    let week = 0;
    let weekday = 0;
    if (this.peek() === "M") {
      form = "M";
      this.at += 1;
      month = this.number();
      this.take(".");
      week = this.number();
      this.take(".");
      weekday = this.number();
    } else if (this.peek() === "J") {
      form = "J";
      this.at += 1;
      month = this.number();
    } else {
      month = this.number();
    }
    let second = 2 * 3600;
    if (this.peek() === "/") {
      this.at += 1;
      second = this.offset();
    }
    return new RuleDate(form, month, week, weekday, second);
  }
}

function isAlpha(c: string): boolean {
  return (c >= "A" && c <= "Z") || (c >= "a" && c <= "z");
}
