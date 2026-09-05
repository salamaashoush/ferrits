# Prompt: Temporal, and the time zone database under the last class of it

`Temporal` is `lib/global/temporal/`, reached as the global node has it. All nine
classes are built and byte-identical to node. This file is what that cost and
what it decided; what is left of the surface is `toLocaleString` on each class,
which is `Intl` and is `NEXT-ICU.md`.

## What a global backed by a library is

`LIBRARIES` in `crates/tsllvm/src/api/mod.rs` is reached from an `import` specifier and
nothing else. node's `Temporal` is a global that no program imports, so
`GLOBAL_LIBRARIES` beside it maps the name to the file:

```rust
pub static GLOBAL_LIBRARIES: &[(&str, &str)] = &[("Temporal", "lib/global/temporal/index.ts")];
```

Three things happen from that one row.

**The loader adds the dependency.** After a file is parsed, `globals_used`
reads oxc's `root_unresolved_references`. A file that names `Temporal` and
never binds it gets `lib/global/temporal/index.ts` added to its `deps` and
`value_deps`, so the module's body runs and its order is constrained like any
import's. A file that never writes the name compiles nothing of it.

**Three name walks fall back.** `module_of`, `namespace_of` and `class_value`
each resolved a namespace by `sym_of(id) -> namespaces[sym]`. An unresolved
global has no symbol, so all three now go through one `namespace_file` helper
that falls back to `GLOBAL_LIBRARIES`. The checker and the builder have their
own copy, as they do for every other name walk, and the two have to agree.

**There is no importable spelling, and that is deliberate.** `Temporal` is
ECMAScript's global, not a surface this project invented, so it carries no
`tsllvm:` prefix: claiming `tsllvm:temporal` would be a second name for the
thing node has one of, under a namespace that means "this project's own". The
dependency is filed under `global:Temporal`, which is not a specifier and which
`cannot resolve` refuses if anyone writes it.

**The library is the surface and the table is what is decided and not built.**
`namespace_of` asks the module first: a name the module exports resolves to it,
and a name it does not falls through to `crates/tsllvm/src/api/`. That is the `Todo` contract
kept by a library instead of a lowering, and it is what makes
`Temporal.ZonedDateTime.from(...)` answer `is declared and not built yet`
rather than `is not exported by`.

A program that binds the name shadows the global and gets its own binding,
which is the rule every other global here follows.

## What the library is

`lib/global/temporal/`, five files, and the split is the import cycle: this compiler
refuses one, and the five plain types name each other, so they share a file.

- `iso.ts` is the calendar as arithmetic over a day number, which is Howard
  Hinnant's `days_from_civil` and `civil_from_days`. No table and no loop, and
  a month length or a leap year falls out of them rather than being asked
  separately. **`epochDayOf` truncates towards zero and does not floor**: the
  era division is Hinnant's and `Math.floor` there is off by one for every
  negative year, which showed up as ISO week 53 where node says 52.
- `duration.ts` holds ten fields that all carry one sign and converts none of
  them.
- `plain.ts` is `PlainDate`, `PlainTime`, `PlainDateTime`, `PlainYearMonth` and
  `PlainMonthDay`.
- `instant.ts` is nanoseconds from the epoch as a `bigint`, which is the one
  field of this surface a double could not hold: a nanosecond count passes 2^53
  within four months of 1970.
- `now.ts` is the clock, and the only part that reads the host.
- `tzif.ts` is the IANA database as RFC 8536 says it: a header, a sorted
  transition array, the offsets they switch between, and a POSIX rule string
  for the years past the last one. A lookup is a binary search.
- `zoned.ts` is `ZonedDateTime`, which is the only class here where a wall
  clock and a point on the timeline are different things.

## The four rules that were measured rather than guessed

**`since` is the negation of `until`, not the walk run the other way.** Those
are different answers, because the calendar walk starts where it is told to:
from 29 February 2020 to 28 February 2021 is eleven months and thirty days one
way and a year less a day the other. The specification computes `until` and
negates it. This was wrong in both directions before it was measured.

**Whether a month too many has been counted is asked of the unconstrained
landing.** That is `ISODateSurpasses`: a year from 29 February lands on an
unconstrained 29 February the calendar has not got, which is past 28 February,
so node answers eleven months and thirty days. Asking the *constrained* date
answers a year, which is wrong and looks right.

**A string always rejects; a property bag constrains.** `overflow` is about the
bag: node constrains `{ month: 13 }` to December and refuses `"2026-13-01"`.
The one exception is the leap second, which is written `:60` and read as `:59`.

**A day is a calendar unit in `add` and a clock unit in a time of day.**
Counting it in both halves moved the date twice, which is the bug that made
`add({ days: 1, hours: 2 })` land two days out.

## The four rules the time zone half was measured into

**A reading that names no single instant is the whole problem, and there are
two shapes of it.** An hour a zone skips names none, and an hour it repeats
names two. `possibleFor` answers nought, one or two, `disambiguation` chooses,
and the two cases are not the same: `earlier` on a skipped 02:30 answers 01:30
and on a repeated 01:30 answers the first of the pair. The gap is measured as
the offset a day either side, which is the specification's own algorithm.

**A transition is a change of *offset*.** A TZif file writes entries that leave
the offset alone, changing only the abbreviation or the daylight flag;
`Africa/Algiers` in 1977 and `Africa/Tripoli` in 1997 are two. Neither node nor
this reports one, so they are dropped as the file is read rather than filtered
at each of the three places that would need to.

**`toString` writes the offset to the minute and `offset` does not.**
`Africa/Monrovia` was 44 minutes and 30 seconds behind UTC until 1972, so its
ISO text says `-00:45`. Reading that back has to find the instant it came from,
which is `match-minutes`: an offset written with no sub-minute part matches a
zone that is seconds away from it. A property bag matches exactly, and that
asymmetry is node's.

**A day is what the zone says it is.** `hoursInDay` is 23, 25 or, in
`Australia/Lord_Howe`, 24.5, and `round({ smallestUnit: "day" })` rounds
against that length rather than against 24 hours. `startOfDay` is not midnight
on a day whose midnight was skipped, which `America/Havana` does.

## The epoch limits, which are five messages rather than one

What this surface can represent is a `Date`'s span with a day of slack either
side: 10^8 days from the epoch, and the extra day so that a `PlainDate` at the
edge is still readable in a zone west of UTC. Every class used to accept
anything and answer something, which was a divergence in each of them rather
than a range this library simply did not police.

Which message a program sees is observable. `iso.ts` holds all five and each
is node's own text.

- A constructor handed a count says the *count* is out of range. A member that
  computed one says the *instant* is.
- A date outside the span says the date is not within the ISO limits. A
  date-time whose instant is outside says the date-time is not.
- Exactly one date-time falls in the gap between those two, which is midnight
  on the earliest date. That is why the second check is a comparison rather
  than the multiplication the rule is written as.
- Date arithmetic that ran off the end says the epoch days did, one day wider
  than a date may be. So `.add({ days: 1 })` on the last date reports the date
  limits and `.add({ days: 2 })` reports these.
- A `PlainYearMonth` says only that it exceeded the range. Its bound is on the
  year and the month rather than on a day.
- A `Duration` field past 2^53 says the duration was not valid. Past 64 bits it
  says something different in each of the three paths that supply one, and a
  sum past `maxTimeDuration` says so by name.

**A field a member's own arithmetic answers is not held to the 2^53 bound.**
`round({ largestUnit: "nanoseconds" })` over three thousand hours is past it
and node answers rather than refusing, so the checks are on the constructor,
where node has them, and `balanced` is how the arithmetic in `duration.ts` gets
past them.

**The checks are one comparison in the common case.** The year decides a date's
range except in the two years the limits fall in, and every `PlainDate` and
`PlainDateTime` this surface builds goes through the check: walking to the
epoch day on each of them was measurable for a test that cannot fire.

## What is not built, and why each

**Every calendar but ISO 8601.** `withCalendar` takes the literal type
`"iso8601"` and no other string, so asking for another is a compile error
naming the calendar rather than a `RangeError` at run time. That is the whole
of how the ISO-only half is said: the type refuses what the library has not
got, which is the API table's contract kept by a signature.

## What the time zone database took

Read the primary source before designing against it: `/usr/share/zoneinfo` is
TZif version 2 or 3, RFC 8536, and every Unix has it. node bundles its own
copy through ICU rather than reading the system's, so the two can disagree and
the version has to be pinned to node's for the output to be node's. This
machine has tzdata 2026c and node 26.8.1 reports `process.versions.tz` as
2026c, which is a coincidence of an up-to-date box rather than a rule.
`ROADMAP.md` carries that as a named divergence.

**Read TZif, not ICU4X.** That was measured rather than assumed and
`NEXT-ICU.md` carries the numbers: ICU4X holds zone timestamps to a quarter
hour because its table exists for name resolution, and 963 of the IANA
database's 221,085 transitions do not land on one, 185 of them since 1970.
`America/Goose_Bay` changed at a minute past the hour through the 1980s. So
this half needed no ICU4X and no locale data, and Temporal was finished before
any of that was decided.

It came to 460 lines of TypeScript, `tzif.ts`, and it was checked against node
before the class over it was written: every zone in the database, every
transition between 1900 and 2450, the offsets either side of each, the instants
a wall clock 30 minutes each side could name, and the walk back. 350,728 lines,
byte for byte.

**An identifier is not a file name.** A name matches case-insensitively and
comes back in the database's own spelling, which is what node does, so
`america/new_york` is `America/New_York` and `Asia/Calcutta` stays itself, a
link being an identifier of its own. A fixed offset is an identifier too,
normalised to `±HH:MM` and refused past minute precision. `posix/` and `right/`
are second copies of the whole database rather than zones, and `Factory` and
`posixrules` are TZif files that are still not zones; node has none of the four
because CLDR's list has none of them, so they are named and everything else is
decided by whether the file parses.

## How it verifies

```
just ledger       # regenerate es/LEDGER.md; it writes the counts into the docs
just abi          # every member's helper exists with the arity it is passed
just test         # byte-identical against node
just conformance  # examples against bun, node and tsc --strict
just types        # one program per construct, and the refusals it expects
just rc           # ./rc-test.sh
just ready        # everything, once, on the final state
```

`tests/conformance/temporal.ts` holds the surface against node,
`tests/conformance/temporal_range.ts` holds the epoch limits and their five
messages, `tests/conformance/temporal_instant_of.ts` holds the two members
that live on other surfaces, and `tests/leaks/temporal.ts` holds what it all
gives back. `benchmarks/micro/temporal.ts` is the six loops the timings below
come from.

A randomised sweep of 220 dates, 110 differences, 60 times, 60 instants and 40
durations was compared byte for byte while it was being written, and a later
one of 320 dates through `toTemporalInstant` and eight members apiece, 1,920
lines at zero differences. Neither is committed, because a committed random
sweep is a test nobody can read the failure of.

## What it costs, against node

`benchmarks/micro/temporal.ts`, 200,000 turns a loop, `--release` on both
sides. node's Temporal is Rust behind a C++ boundary; this is TypeScript this
compiler compiled.

| loop | tsllvm | node |
| --- | --- | --- |
| whole benchmark | 230 ms | 733 ms |
| `toTemporalInstant` | 6 ms | 54 ms |
| `Instant.add` | 32 ms | 107 ms |
| `Instant.toString` | 58 ms | 188 ms |
| `PlainDate.add` | 27 ms | 116 ms |
| `PlainDate.toString` | 35 ms | 143 ms |
| `ZonedDateTime.add` | 67 ms | 125 ms |

The zone lookup is the narrowest of them and is the one with a syscall's worth
of data behind it. Everything else is between three and nine times.

## The traps

**`lib/` is packed into the binary by `crates/tsllvm/build.rs`, so a change to a `.ts` file
under it needs `cargo build`.** Running the compiler against the old binary
compiles the *unpacked* copy in `~/.cache/tsllvm/runtime/<hash>/`, which is the
previous version, and the error messages name that path rather than the source.

**A member missing from a library class is `has no method`, not a `Todo`.** The
fall-through to the API table is at the *namespace* level, `Temporal.X`, and
does not reach an instance member. So a class the library exports has to carry
its whole surface or accept that the ledger counts the rest as undeclared.

**A cycle between library files is allowed now, and it was not.** The five
plain types name `ZonedDateTime` and it names them back, which is what node's
own surface looks like and what `tsc` accepts. `crates/tsllvm/src/loader.rs` used to refuse
any cycle; it now asks whether the importing file *reads* the import as its
body runs, which a class named inside a method is not. `ROADMAP.md` has the
rule and the two things that had to come with it.

**The regexp engine has no backtracking stack**, so `(?:(\d+)Y)?` is refused by
name. The ISO duration parser is a scan, which is also where the ordering rule
lives: `P1M1Y` is not a duration and a pattern allowing each part independently
would have taken it.

**`Number(x)` used to take a string and nothing else.** It converts every shape
with a numeric form now, which this surface needed for `Number(bigint)`, and it
takes a nullish one too: `Number(undefined)` is NaN and `Number(null)` is zero.

**A member of this surface may live on another one.** `toTemporalInstant` is on
`Date.prototype` and the four instants are on `Stats`, and no row in
`crates/tsllvm/src/api/` can spell what they answer: a class here is an ordinary program
class with no `ty::BUILTINS` row and no `t!` arm. `lib/global/temporal/extend.ts`
carries the declaration and the body through the same declaration merging
`crates/tsllvm/src/infer/extend.rs` gives a program, and `GLOBAL_LIBRARY_MEMBERS` in
`crates/tsllvm/src/api/mod.rs` is what carries this module into a file that names one of them
and never names `Temporal`. The write half is not a use: `X.prototype.m = f` is
the definition site, so the file defining these does not become its own
dependency.

**A `Stats` instant is nanoseconds and `atimeMs` is a double**, which is short
about four hundred of them for any date since 1970. So the four read `atimeNs`
and its siblings, which are node's own names under `bigint: true` and are
always here. Adding them found the other half: `birthtime` fell back to the
change time on Linux, where node asks `statx` for a real creation time, so
`runtime/fs.c` asks for it too.
