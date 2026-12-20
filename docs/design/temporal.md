# Temporal

`Temporal` is a library, `lib/global/temporal/`, reached as the global node
has it. All nine classes are built and byte-identical to node, as ordinary
TypeScript classes this compiler compiles into the program that names them,
with no row in `ty::BUILTINS` and no arm in the compiler for any of them. Two
decisions shaped it: the ISO calendar is the calendar, and the IANA time zone
database is read off the machine as RFC 8536 TZif files rather than bundled,
which makes the zone data a named divergence and cost 460 lines of TypeScript
rather than a dependency. `toLocaleString` on each class goes through `Intl`
and is [intl.md](intl.md)'s.

## A global backed by a library

`GLOBAL_SOURCES` in `crates/ferrits/src/api/libs.rs` maps the name to the file:
`("Temporal", "lib/global/temporal/index.ts")`. Three things follow from that
one row. The loader adds the dependency: after a file is parsed,
`globals_used` reads oxc's unresolved references, and a file that names
`Temporal` and never binds it gets the module added to its `deps` and
`value_deps`, so the module's body runs and its order is constrained like any
import's, while a file that never writes the name compiles nothing of it.
Three name walks fall back: `module_of`, `namespace_of` and `class_value` each
resolve a namespace through its symbol, an unresolved global has no symbol, so
all three go through one `namespace_file` helper on each of the checker's and
the builder's sides. And the library is the surface while the table is what
is decided and not built: `namespace_of` asks the module first and a name it
does not export falls through to `crates/ferrits/src/api/`, which is how a
`Todo` contract is kept by a library instead of a lowering. The fall-through is
at the namespace level and does not reach an instance member, so a class the
library exports carries its whole surface or the ledger counts the rest as
undeclared.

There is no importable spelling, deliberately. `Temporal` is ECMAScript's
global rather than a surface this project invented, so a `ferrits:temporal`
would be a second name for the thing node has one of, under a prefix that means
"this project's own". The dependency is filed under `global:Temporal`, which is
not a specifier. A program that binds the name shadows the global, as for every
other global here.

A member of the surface may live on another one. `Date.prototype.toTemporalInstant`
answers a `Temporal.Instant`, which no table row can spell, so
`lib/global/temporal/extend.ts` carries the declaration and the body through
the same declaration merging [extend.md](extend.md) gives a program, and
`GLOBAL_LIBRARY_MEMBERS` in `crates/ferrits/src/api/mod.rs` carries the module
into a file that names `toTemporalInstant` and never names `Temporal`. The four
`Stats` instants are the same mechanism, and they read `atimeNs` and its
siblings rather than the doubles, which are short about four hundred
nanoseconds for any date since 1970; those are node's own names under
`bigint: true` and are always here. A `BigIntStats` carries the same four
instants, declared beside them.

## The library

Five files under `lib/global/temporal/`, and the split is what the import
cycle rule allows: the five plain types name `ZonedDateTime` and it names them
back, which is what node's own surface looks like, and the loader allows a
cycle where neither body reads the other as it runs ([modules.md](modules.md)).

`iso.ts` is the calendar as arithmetic over a day number, Howard Hinnant's
`days_from_civil` and `civil_from_days`, with no table and no loop, so a month
length or a leap year falls out of them. `epochDayOf` truncates towards zero
and does not floor, because the era division is Hinnant's and a floor there is
off by one for every negative year, which showed as ISO week 53 where node
says 52. `duration.ts` holds ten fields that all carry one sign and converts
none of them. `plain.ts` is `PlainDate`, `PlainTime`, `PlainDateTime`,
`PlainYearMonth` and `PlainMonthDay`. `instant.ts` is nanoseconds from the
epoch as a `bigint`, the one field a double could not hold, a nanosecond count
passing 2^53 within four months of 1970. `now.ts` is the clock and the only
part that reads the host. `tzif.ts` is the IANA database as RFC 8536 says it: a
header, a sorted transition array, the offsets they switch between, and a POSIX
rule string for the years past the last one, so a lookup is a binary search.
`zoned.ts` is `ZonedDateTime`, the only class where a wall clock and a point on
the timeline are different things.

The ISO duration parser is a scan rather than a pattern, which is also where
the ordering rule lives: `P1M1Y` is not a duration and a pattern allowing
each part independently would have taken it.

## Four calendar rules, measured rather than guessed

`since` is the negation of `until`, not the walk run the other way. Those are
different answers because the calendar walk starts where it is told to: from
29 February 2020 to 28 February 2021 is eleven months and thirty days one way
and a year less a day the other, and the specification computes `until` and
negates it. Whether a month too many has been counted is asked of the
unconstrained landing, which is `ISODateSurpasses`. A year from 29 February
lands on an unconstrained 29 February the calendar has not got, which is past
28 February, so node answers eleven months and thirty days. Asking the
constrained date answers a year, which is wrong and looks right. A string
always rejects and a property bag constrains: `overflow` is about the bag, node
constraining `{ month: 13 }` to December and refusing `"2026-13-01"`, with the
leap second the one exception, written `:60` and read as `:59`. And a day is a
calendar unit in `add` and a clock unit in a time of day; counting it in both
halves moved `add({ days: 1, hours: 2 })` two days.

## Four time zone rules

A reading that names no single instant is the whole problem, and there are two
shapes of it: an hour a zone skips names none and an hour it repeats names
two. `possibleFor` answers nought, one or two, `disambiguation` chooses, and
the two cases differ: `earlier` on a skipped 02:30 answers 01:30 and on a
repeated 01:30 answers the first of the pair. The gap is measured as the offset
a day either side, which is the specification's own algorithm.

A transition is a change of offset. A TZif file writes entries that leave the
offset alone and change only the abbreviation or the daylight flag,
`Africa/Algiers` in 1977 and `Africa/Tripoli` in 1997 being two, and neither
node nor this reports one, so they are dropped as the file is read.

`toString` writes the offset to the minute and `offset` does not.
`Africa/Monrovia` was 44 minutes and 30 seconds behind UTC until 1972, so its
ISO text says `-00:45`, and reading that back has to find the instant it came
from, which is `match-minutes`: an offset written with no sub-minute part
matches a zone that is seconds away from it, while a property bag matches
exactly. That asymmetry is node's.

A day is what the zone says it is. `hoursInDay` is 23, 25 or, in
`Australia/Lord_Howe`, 24.5, and `round({ smallestUnit: "day" })` rounds
against that length. `startOfDay` is not midnight on a day whose midnight was
skipped, which `America/Havana` does.

An identifier is not a file name. A name matches case-insensitively and comes
back in the database's own spelling, so `america/new_york` is
`America/New_York` and `Asia/Calcutta` stays itself, a link being an identifier
of its own. A fixed offset is an identifier too, normalised to `±HH:MM` and
refused past minute precision. `posix/` and `right/` are second copies of the
whole database rather than zones, and `Factory` and `posixrules` are TZif files
that are not zones; node has none of the four because CLDR's list has none, so
they are named and everything else is decided by whether the file parses.

## The epoch limits

What this surface represents is a `Date`'s span with a day of slack either
side: 10^8 days from the epoch, and the extra day so a `PlainDate` at the edge
is still readable in a zone west of UTC. Every class used to accept anything
and answer something, which was a divergence in each rather than a range the
library did not police. Which message a program sees is observable, so
`iso.ts` holds all five in node's own text. A constructor handed a count says
the count is out of range and a member that computed one says the instant is.
A date outside the span says the date is not within the ISO limits and a
date-time whose instant is outside says the date-time is not; exactly one
date-time falls between those two, midnight on the earliest date, which is why
the second check is a comparison rather than the multiplication the rule is
written as. Date arithmetic that ran off the end says the epoch days did, one
day wider than a date may be. A `PlainYearMonth` says only that it exceeded
the range. A `Duration` field past 2^53 says the duration was not valid, and a
sum past `maxTimeDuration` says so by name. A field a member's own arithmetic
answers is not held to the 2^53 bound, since `round({ largestUnit:
"nanoseconds" })` over three thousand hours is past it and node answers, so
the checks are on the constructor, where node has them. They are one
comparison in the common case: the year decides a date's range except in the
two years the limits fall in, and walking to the epoch day on every
`PlainDate` was measurable for a test that cannot fire.

## The time zone database

`/usr/share/zoneinfo` is TZif version 2 or 3 on every Unix. Node bundles its
own copy through ICU, so the two agree while the machine is up to date (both
2026c here, which `process.versions.tz` and `/usr/share/zoneinfo/tzdata.zi`
each say) and part wherever a zone's rules changed between the release node
was built against and the one the machine has. That is the opposite answer to
the trust store in [crypto.md](crypto.md) and for the reason given there: a
zone's rules are output, so the version has to be pinned, and what pins it is
the machine rather than the build. A program that needs an exact set has no
argument to pass, which is what makes this a divergence rather than a choice,
and it is named in [contract.md](contract.md).

ICU4X was measured for this half and declined before Temporal was finished:
its table holds zone timestamps to a quarter hour because it exists for name
resolution, and 963 of the IANA database's 221,085 transitions do not land on
one, 185 of them since 1970; `America/Goose_Bay` changed at a minute past the
hour through the 1980s. `tzif.ts` was checked against node before the class
over it was written: every zone in the database, every transition between 1900
and 2450, the offsets either side of each, the instants a wall clock 30 minutes
each side could name, and the walk back, 350,728 lines byte for byte.

## What is not built

Every calendar but ISO 8601. `withCalendar` takes the literal type `"iso8601"`
and no other string, so asking for another is a compile error naming the
calendar rather than a `RangeError` at run time: the type refuses what the
library has not got, which is the API table's contract kept by a signature.
`toLocaleString` on `PlainYearMonth` and `PlainMonthDay` throws the
`RangeError` node throws for them, their calendar being `iso8601` where every
locale's is its own.

## What it costs, and how it is held

`benchmarks/micro/temporal.ts`, 200,000 turns a loop, `--release` on both
sides. Node's Temporal is temporal_rs, Rust behind a C++ boundary; bun's is
JavaScriptCore's own C++ with an `Int128` inside each instant; this is
TypeScript this compiler compiled, with the instant a `bigint`.

| loop | ferrits | bun | node |
| --- | --- | --- | --- |
| whole benchmark | 134 ms | 179 ms | 733 ms |
| `toTemporalInstant` | 3 ms | 8 ms | 54 ms |
| `Instant.add` | 13 ms | 18 ms | 107 ms |
| `Instant.toString` | 31 ms | 35 ms | 188 ms |
| `PlainDate.add` | 20 ms | 30 ms | 116 ms |
| `PlainDate.toString` | 30 ms | 41 ms | 143 ms |
| `ZonedDateTime.add` | 37 ms | 45 ms | 125 ms |

The instant rows are where JSC's `Int128` used to win, at 19 and 37 ms
against its 18 and 35. What closed them was not this library. A `bigint` that
fits sixty-two bits is a word in the runtime now, with 128-bit arithmetic on
two of them; an epoch in nanoseconds is sixty-one bits, so it is added and
compared in registers and allocates nothing, which is what the `Int128` bought
JSC. `runtime/bigint.h` has the representation. Two counting rules landed on
the same profile: a copy keeps its source only where the copy is kept, so
`whole` stopped counting its error message on every call, and `%` over two
whole doubles is the machine's remainder rather than `fmod`.

`tests/conformance/temporal.ts` holds the surface against node,
`temporal_range.ts` the epoch limits and their five messages,
`temporal_instant_of.ts` the two members that live on other surfaces, and
`tests/leaks/temporal.ts` what it all gives back. A randomised sweep of 320
dates through `toTemporalInstant` and eight members apiece, 1,920 lines, ran at
zero differences and is not committed, a committed random sweep being a test
nobody can read the failure of. The ledger under `docs/roadmap.md` counts
Temporal's 243 members from the engine dump, all built.
