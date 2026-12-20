// engine-lacks: browser a zone database, every zone reading UTC in a page
// `Date.prototype.toTemporalInstant` and the four `Stats` instants, which are
// members of `Temporal` living on surfaces the API table laid out.
//
// The point of this file is what it does *not* write. `Temporal` never appears
// in it, so the unresolved-reference scan that carries `lib/global/temporal/` finds no
// reason to; what carries it is the member name, which is
// `GLOBAL_LIBRARY_MEMBERS` in `crates/ferrits/src/api/mod.rs`. A row in `crates/ferrits/src/api/date.rs`
// could not have declared these: an `Instant` is an ordinary program class in
// a `lib/` module, with no `ty::BUILTINS` row and no `t!` arm to spell its
// type, so the declaration and the body are both in `lib/global/temporal/extend.ts`
// through the same declaration merging a program's own extension uses.
import { statSync, unlinkSync, utimesSync, writeFileSync } from "node:fs";

for (const ms of [0, -1, 1, 1000, -1000, 1234567890123, 8640000000000000, -8640000000000000]) {
  const i = new Date(ms).toTemporalInstant();
  console.log(ms, i.toString(), i.epochNanoseconds, i.epochMilliseconds);
}

// An invalid date is `BigInt(NaN)` rather than a member refusing by name,
// which is why `toTemporalInstant` reads the count straight rather than going
// through `Instant.fromEpochMilliseconds`.
try {
  console.log(new Date(NaN).toTemporalInstant().toString());
} catch (e) {
  console.log((e as Error).name + ": " + (e as Error).message);
}

// The instants a `Stats` carries are nanoseconds and the `*Ms` fields are
// doubles, which are short of about four hundred of them for any date since
// 1970. The times are set here rather than taken from the clock so the digits
// below the millisecond are a fact about the file rather than about when the
// program ran, which is what makes them comparable at all.
const path = "/tmp/ferrits-temporal-instant.txt";
writeFileSync(path, "x");
utimesSync(path, 1234567890.123456789, 1700000000.987654321);
const s = statSync(path);
console.log(s.atimeInstant.toString(), s.mtimeInstant.toString());
console.log(s.atimeInstant.epochNanoseconds, s.mtimeInstant.epochNanoseconds);
console.log(s.atimeInstant.epochMilliseconds === Math.floor(s.atimeMs));
console.log(s.mtimeInstant.epochMilliseconds === Math.floor(s.mtimeMs));
console.log(s.ctimeInstant.epochMilliseconds === Math.floor(s.ctimeMs));
console.log(s.birthtimeInstant.epochMilliseconds === Math.floor(s.birthtimeMs));
console.log(s.mtimeInstant.toString() === s.mtimeInstant.toJSON());
// The birth time is `statx`'s on Linux and `st_birthtimespec`'s on macOS: a
// real creation time rather than the change time, which is what it used to
// fall back to here and what made `birthtime` and `ctime` one number.
console.log(s.birthtimeInstant.epochNanoseconds <= s.ctimeInstant.epochNanoseconds);
unlinkSync(path);
