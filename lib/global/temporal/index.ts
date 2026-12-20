// `Temporal`, as a `lib/` module rather than a table.
//
// Nine classes, a namespace object for the clock, and arithmetic over an epoch
// under all of it. That is what `lib/` is for: there is no syscall here except
// the two `Now` makes, so a table would have been a line per member and a call
// boundary in the middle of every `add`. A class here is an ordinary program
// class, which is why the whole surface costs no `ty::BUILTINS` row and no
// `t!`, `Display` or `mir::rc_managed` arm.
//
// A program reaches it as the global node has, `Temporal.PlainDate.from(...)`,
// which is `GLOBAL_LIBRARIES` in `crates/ferrits/src/api/mod.rs`: the loader makes this file
// a dependency of any file naming `Temporal` and the name resolves to this
// module's namespace. There is no specifier for it and deliberately so:
// `GLOBAL_LIBRARIES` and `NEXT-TEMPORAL.md` both say why, which is that
// claiming `ferrits:temporal` would be a second name for a surface the standard
// gives one.
//
// **The calendar is ISO 8601 and nothing else.** Every other calendar is a
// data table, `calendarId` answers `"iso8601"`, and `withCalendar` takes that
// name and no other: that is the ISO-only half said out loud rather than a
// calendar that quietly is not the one asked for.
//
// The time zone half is here, and it is `tzif.ts` reading
// `/usr/share/zoneinfo` rather than a library. `ZonedDateTime` names the plain
// types and they name it back, which is a cycle the loader now allows: no
// module body here reads another as it runs, so there is an order after all.

// `Date.prototype.toTemporalInstant` and the four `Stats` instants, which are
// members of this surface living on surfaces the table laid out. Imported for
// the side effect there is none of: an extension's declaration and its body
// are collected wherever the file carrying them is in the graph, and the
// assignments emit nothing.
import "./extend.ts";

export { Duration } from "./duration.ts";
export type {
  DurationLike, DurationRoundOptions, DurationTotalOptions, RoundingMode, TimeUnit,
} from "./duration.ts";
export { Instant } from "./instant.ts";
export type { InstantDifferenceOptions } from "./instant.ts";
export { PlainDate, PlainDateTime, PlainMonthDay, PlainTime, PlainYearMonth } from "./plain.ts";
export type {
  AssignOptions, CalendarName, DifferenceOptions, Overflow, PlainDateLike, PlainDateTimeLike,
  PlainTimeLike, RoundOptions, ShowCalendar,
} from "./plain.ts";
export { Now } from "./now.ts";
export { ZonedDateTime } from "./zoned.ts";
export type {
  Disambiguation, OffsetOption, ShowOffset, ShowTimeZone, StartOfDayZone, TransitionOptions,
  ZonedAssignOptions, ZonedDateTimeLike, ZonedShowOptions,
} from "./zoned.ts";
