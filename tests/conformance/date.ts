// engine-lacks: browser a zone database, every zone reading UTC in a page
// bun-diverges: JavaScriptCore names an invalid `toISOString` differently.
// node says "Invalid time value", which is the message the specification's own
// `RangeError` carries, and bun says "Invalid Date". node is the reference the
// contract names.
//
// `Date`, as an instant and the civil calendar over it.
//
// The local getters read this machine's zone, so what they answer is not fixed
// text: all three engines are run here on the same machine and compared to each
// other, which is what makes a zone-dependent answer testable at all.
//
// A date is a counted object rather than an unboxed double, and the last line
// is why: JavaScript compares two dates by identity.

const d = new Date(1735689600000);
console.log(d.getTime(), d.valueOf(), d.toISOString(), d.toJSON());

// UTC is arithmetic on the instant and nothing else.
console.log(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate(), d.getUTCDay());
console.log(d.getUTCHours(), d.getUTCMinutes(), d.getUTCSeconds(), d.getUTCMilliseconds());

// Months count from zero and days of the month from one, which is the one
// place this calendar disagrees with every other.
console.log(new Date(Date.UTC(2025, 0, 31)).toISOString());

// Every argument overflows into the next rather than clamping: month 12 is
// January of the following year, and day 0 is the last day of the previous
// month.
console.log(Date.UTC(2024, 12, 1), Date.UTC(2025, 0, 1));
console.log(new Date(Date.UTC(2025, 2, 0)).toISOString());
console.log(new Date(Date.UTC(2024, 1, 29)).toISOString());

// A two-digit year means 19xx, which is the one piece of 1995 still required.
console.log(new Date(Date.UTC(95, 11, 25)).toISOString());

// Before the epoch, where a truncating division would answer the wrong day.
console.log(new Date(-1).toISOString(), new Date(-86400000).toISOString());
console.log(new Date(-86400001).getUTCFullYear(), new Date(-86400001).getUTCMonth(),
            new Date(-86400001).getUTCDate(), new Date(-86400001).getUTCHours());

// 1970-01-01 was a Thursday, so day-of-week walks backwards correctly too.
console.log(new Date(0).getUTCDay(), new Date(-86400000).getUTCDay(),
            new Date(-7 * 86400000).getUTCDay());

// The ends of the range, where the year needs six digits and a sign.
console.log(new Date(8.64e15).toISOString(), new Date(-8.64e15).toISOString());

// Outside it there is no date at all, and every field is NaN.
console.log(new Date(8.64e15 + 1).getTime(), isNaN(new Date(NaN).getTime()));
console.log(isNaN(new Date(8.64e15 + 1).getUTCFullYear()));
try {
  console.log(new Date(NaN).toISOString());
} catch (e) {
  console.log("iso:", (e as Error).message);
}

// A leap year every four years, not every hundred, and again every four
// hundred: 2000 had a 29 February and 1900 did not.
console.log(new Date(Date.UTC(2000, 1, 29)).toISOString());
console.log(new Date(Date.UTC(1900, 1, 29)).toISOString());

// The local reading and the zone it came from. The offset is minutes and its
// sign is the opposite of the one people say out loud.
const local = new Date(1735689600000);
console.log(local.getTimezoneOffset() === new Date(1735689600000).getTimezoneOffset());
console.log(local.getFullYear() >= 2024 && local.getFullYear() <= 2025);
console.log(local.getTime() - local.getTimezoneOffset() * 60000
            === Date.UTC(local.getFullYear(), local.getMonth(), local.getDate(),
                         local.getHours(), local.getMinutes(), local.getSeconds(),
                         local.getMilliseconds()));

// A local civil time back to an instant, and out again the same way. This is
// the round trip a zone offset cache gets wrong if its window straddles a
// daylight transition.
const civil: [number, number, number, number, number, number][] = [
  [2025, 0, 15, 12, 30, 0], [2025, 5, 15, 12, 30, 0],
  [2025, 2, 30, 4, 0, 0], [2025, 9, 26, 4, 0, 0],
];
for (const parts of civil) {
  const [y, mo, day, h, mi, s] = parts;
  const t = new Date(y, mo, day, h, mi, s);
  console.log(t.getFullYear(), t.getMonth(), t.getDate(), t.getHours(), t.getMinutes(), t.getSeconds());
}

// A walk across both daylight transitions in half-hour steps, which is what
// defeats a cached zone offset that was taken too wide.
let hours = "";
for (let t = 1743289200000; t <= 1743303600000; t += 1800000) {
  hours += new Date(t).getHours() + ":" + new Date(t).getTimezoneOffset() + " ";
}
for (let t = 1761433200000; t <= 1761447600000; t += 1800000) {
  hours += new Date(t).getHours() + ":" + new Date(t).getTimezoneOffset() + " ";
}
console.log(hours.trim());

// Alternating between two far-apart instants, which thrashes a two-entry cache
// and is where a stale offset would show.
let alt = "";
for (let i = 0; i < 6; i++) {
  alt += new Date(i % 2 === 0 ? 1743296400000 : 1761440400000).getHours() + " ";
}
console.log(alt.trim());

// The clock is the wall clock, which is the bug this line exists for:
// `ts_now_ms` read `CLOCK_MONOTONIC` and so answered milliseconds since boot,
// putting `new Date()` in January 1970. Nothing compared `Date.now()` against
// an engine because it has no fixed answer, so what is checked is what does
// hold: that it is the same clock the constructor reads, and that the year is
// one a person could be running this in.
const spread = Math.abs(Date.now() - new Date().getTime());
console.log(spread < 5000, new Date().getUTCFullYear() >= 2025);

// Two dates with the same instant are two objects.
console.log(new Date(0) === new Date(0), d === d);
