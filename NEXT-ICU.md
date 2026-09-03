# Prompt: `Intl`, and the locale data a compiler can choose

`src/api/intl.rs` is four `Todo`s and a one-line note saying ICU4X is the
answer. This file is that note measured: which versions have to match, why the
platform's copy is the wrong source however convenient it is, and the thing
this compiler can do that node cannot.

Nothing here is built yet. What is here is what was read before designing
against it, so the next session does not re-derive it.

## The versions that have to match

Read off this machine rather than remembered:

```
node 26.8.1     ICU 78.3   CLDR 48.0   Unicode 17.0   tz 2026c   (bundled)
this machine    ICU 78.3                              tzdata 2026c
ICU4X           2.3.0, and its datagen pins each of the three by tag
```

They agree today on an up-to-date box and that is a coincidence, not a rule.
The contract's first line is that the observable result is node's, and CLDR
changes formats between releases, so **whatever the source, the versions are
pinned to node's**. `icu4x-datagen` takes `--cldr-tag`, `--icuexport-tag` and
`--tzdb-tag`, which is the whole of how that is done.

## Why not the platform's ICU

Linking `/usr/lib/libicui18n.so` is the cheapest thing to write and it is
wrong here: it makes the output of a compiled program a function of the machine
that compiled it. That is a divergence a program cannot see, which is the
failure mode `ROADMAP.md` exists to prevent.

`ROADMAP.md` does link the platform for TLS trust anchors, and that does not
transfer. A trust store is **policy that should track the platform**, and one
going stale is a security bug. A locale format is **output**, and the contract
names output as node's. Opposite answers, and for the reason rather than by
taste.

Everyone who owes identical output reached the same place. Rust's `std` has no
locale support at all and the ecosystem settled on ICU4X, whose data is an
explicit provider; `rust_icu` binds the system's ICU4C and documents
version-matching as its headline problem, ICU4C renaming every exported symbol
with a version suffix. Swift is the sharper case, because Apple had the
platform copy and chose against it: Foundation on Darwin used the OS's private
`libicucore` and corelibs-foundation on Linux shipped its own, the two differed for
years, and the 2023 rewrite settled it with **FoundationICU**, a pinned
vendored fork. Java bundles CLDR, Go's `x/text` bakes CLDR-derived tables, and
every browser bundles ICU.

## Why not vendoring ICU4C either

It is the one route that is byte-identical to node by construction, being the
same implementation and the same data, and it is what node and Swift both do.
It costs a ~30 MB floor in every binary and gives up the thing below.

## What this compiler can do and node cannot

Node is a JIT. Any string can reach `new Intl.NumberFormat(x)` at run time, so
it ships every locale. This compiler sees the whole program, and the mechanisms
for using that are already here:

- **The type can carry the locale, and one thing has to change first.**
  `Ty::StrLit` and `Ty::StrSet` exist and an annotated `const L: "de-DE"` has
  the first, so `api::Ret::args()` would see the value with no tracing pass at
  all. What does not work yet is the form a program actually writes: `const L =
  "de-DE"` widens to `string` here, where tsc infers `"de-DE"`. Measured, so
  that is a gap on its own terms rather than an ICU one:

  ```ts
  function f(x: "en" | "fr"): void {}
  const g = "fr";
  f(g);            // tsc accepts this; this compiler answers `found `string``
  ```

  `types.sh` says rejecting a program tsc accepts is a failure, so this is
  already a bug on its own. **It is not the one to fix for this, though.**
  Making `const` keep the literal type is a change to every binding in every
  program, and TypeScript only gets away with it because it has a notion this
  compiler does not: a *fresh* literal type, which widens again the moment it
  reaches a mutable position or a return. Without that, `let y = x` and
  `function f() { const s = "a"; return s; }` both come out narrower than tsc
  and a program that reassigns either is refused.

  The narrow fix is the one to take: `written_name(n)` already answers a
  question about the *call site* rather than about a type, so following an
  identifier to its `const` declarator's string literal is a change to one
  helper with no blast radius at all. That is what reads a locale out of a
  binding, and the widening bug stays a separate entry with its own test.
- **The token at the call is readable today.** `written_name(n)` and
  `written_opt(n, key)` read a name and an option out of a call site, which is
  how `crypto.subtle` picks a different operation for `"AES-GCM"` than for
  `"ECDSA"`. That covers `new Intl.NumberFormat("de-DE")` written out, and
  nothing else, until the widening above is fixed.
- **The link already drops what is unused.** `src/main.rs` passes
  `-ffunction-sections -fdata-sections` and `--gc-sections`, which is why a
  program that never opens a socket carries none of `runtime/tls.c`.
- **A generated artefact is already cached by hash**, under
  `~/.cache/tsllvm/runtime/<hash>/`, which is where a per-program data slice
  goes.

`--gc-sections` will not do this on its own, and that is the trap: a table
keyed by a locale string at run time references every entry, so nothing drops.
The builder has to *choose which blobs to emit*, the way it already chooses
which runtime helpers to declare through `used_rt`.

`icu4x-datagen --markers all --locales de en-AU --format blob` is that call,
and `--markers-for-bin` is ICU4X's own version of the same idea.

## The bar, measured

node 26.8.1 on this machine, 200,000 iterations each:

```
NumberFormat.format          42ms      Collator.compare              9ms
currency format              43ms      PluralRules.select           25ms
DateTimeFormat.format       147ms      Date.toLocaleString("de-DE") 126ms
constructing a NumberFormat 652ms
```

**Constructing one costs sixteen times what formatting with it does**, and
that is the number this compiler should be looking at. Node pays 3.3
microseconds per constructor because it negotiates the locale, resolves the
options against what the data has, and builds the state, every time, at run
time. Where the locale and the options are written at the call, all three are
compile-time work here: the resolved state is a constant and the constructor
is whatever it takes to point at it.

The formatting itself is ICU4X against ICU4C, so parity rather than a win is
the thing to expect there, and any large gap in either direction is worth
finding out about rather than assuming.

## The rule for a locale the compiler cannot read

Three tiers, and the third is where the flags are.

1. **Written, or a literal type.** `new Intl.NumberFormat("de-DE")` and
   `const L = "de-DE"; new Intl.NumberFormat(L)` are the same question: the
   type is `StrLit`. Emit that locale and its BCP-47 fallback chain, for that
   component only.
2. **The system locale**, which is what the no-argument form uses. Not knowable
   at compile time, so the slice carries the build machine's locale.
3. **`--icu=full`** for everything and **`--icu=de,fr,ja`** for a named set,
   which is how a program that reads a locale from a request header says so.

**That second tier is a divergence and it goes in `ROADMAP.md` by name**: a
binary built where `LANG=de_DE` and run where `LANG=ja_JP` formats as the slice
it carries, and node honours the run-time locale because it ships all of it.
The `--icu` help has to say so too, or the first person to hit it will think it
is a bug rather than a build flag they did not pass.

## What ICU4X 2.3.0 actually offers

Read from the clone rather than from the documentation.

`ffi/capi/src/` is the C surface and it covers the whole of what `Intl` needs:
`decimal.rs` and `fixed_decimal.rs`, `date_time_formatter.rs`,
`zoned_date_time_formatter.rs`, `collator.rs`, `pluralrules.rs`, `list.rs`,
`displaynames.rs`, `segmenter_word.rs` and three siblings, `casemap.rs`,
`normalizer.rs`, and `provider.rs` for loading a blob.

**The time zone database comes with it**, which is the finding that changes the
order of this work. `components/time/src/zone/offset.rs` has
`VariantOffsetsCalculator`, exposed through the C API as
`compute_offsets_from_time_zone_and_date_time` and
`..._and_timestamp`, and `VariantOffsets` is `{ standard, daylight: Option }`.
That is exactly what `ZonedDateTime` needs in both directions and what its
disambiguation of a repeated or skipped hour is made out of. There is no
separate TZif reader to write.

`ffi/ecma402/` exists and describes itself as **experimental**. Read it before
depending on it rather than instead of the components.

## How big each component's data actually is

`provider/data/` in the clone is the baked form, every locale, as Rust source
holding byte literals. So these are an upper bound on the compiled blob rather
than the blob itself, and the next session should generate one and measure it.
They are enough to decide the order:

```
time              200K      calendar           72K
decimal           212K      casemap           192K
plurals           100K      locale_fallback    80K
list              340K      normalizer        872K
collator          3.6M      properties        3.9M
segmenter          13M      locale             19M
datetime           21M      experimental       44M
```

**The time zone half is essentially free.** `time` is four markers and about
84K of source between them, of which `timezone_periods_v1` is 24K and is the
transition data for *every* IANA zone. There is nothing to slice: a program
that touches `ZonedDateTime` can carry the whole database and not notice.
That, and the offsets calculator above, is why this half goes first.

**It also means no static library, for this half at least.** The shape of
`TimezonePeriods` decides it: a zero-trie from zone name to an entry, a list of
periods per zone that is *enumerated chronologically* rather than a rule set,
and a deduplicated table of 99 unique offset pairs indexed by a `u8`. That is a
sorted array and a binary search. The compiler is Rust, so it can depend on
`icu_time` directly and **emit** the table into the program as constant data,
the way `src/regex/` emits a matcher, and the runtime stays C with a lookup in
it. Linking `icu_capi` as a staticlib is the other route and is not needed to
answer this question.

**Verify the precision before building on it.** `ZoneNameTimestamp` is
*quarter-hours* since the epoch and its own documentation says so: "As this
type is only used for time zone name resolution, it does not store a
full-precision timestamp internally", and `epoch_seconds` carries a hardcoded
fixup for nine historical transitions that do not land on a quarter hour. Most
real transitions are on the boundary and the fixups are presumably the rest,
but that is an inference and `ZonedDateTime` needs the exact instant: node
answers a transition to the second and a program can see the difference across
one. **Diff ICU4X's transitions against `/usr/share/zoneinfo` for every zone
before choosing it.** If it is lossy, the fallback is reading TZif directly,
RFC 8536, pinned to node's `process.versions.tz`, which is a reader and a
binary search and no dependency at all.

`decimal`, `plurals` and `list` are the same story at every locale, so
`NumberFormat`, `PluralRules` and `ListFormat` need no slicing either.

**Slicing is for four components**: `datetime`, `locale`, `segmenter` and
`collator`, which are 57M of the 61M. Those are the ones where a program that
writes `"de-DE"` should carry `de-DE` and nothing else, and the ones the
`--icu` flags exist for.

## The order

**1. The time zone half, which finishes Temporal.** `ZonedDateTime` is 51 of
the 80 members `es/LEDGER.md` still counts against Temporal, and
`Temporal.Now.zonedDateTimeISO` is the one member of `Now` that is not built.
`NEXT-TEMPORAL.md` says what the class needs; this file says where the data
comes from. It needs only the `time` component's markers, so it is also the
smallest possible first slice of the dependency: one crate, one datagen call,
one blob, and a surface whose right answers are already written down.

**2. `Intl` itself**, in the order programs reach for it: `NumberFormat`,
`DateTimeFormat`, `Collator`, `PluralRules`, then `ListFormat`,
`RelativeTimeFormat`, `DisplayNames`, `Segmenter`.

**3. The `toLocaleString` members that wait on it**, which are on `Date`,
`Number`, `BigInt`, `String`, `Array` and all eight built Temporal classes.
`es/LEDGER.md` counts each of them today and the count is how this is
measured, not a grep.

## The traps, before they are paid for

**ICU4X is not ICU4C.** Same CLDR version does not mean the same bytes out:
they are two implementations, and skeleton resolution, compact notation and
collation tailoring are where implementations drift. Firefox's migration hit
exactly those. Every case that differs from node is measured and recorded by
name rather than papered over, and if a case cannot be reconciled it belongs in
`examples/divergent/` with the reason on its first line.

**`Intl.DateTimeFormat` is where the two halves meet.** Its `timeZone` option
needs the tz data and its formats need CLDR, so it cannot be built before both
slices exist. That is another reason the tz half goes first.

**The data slice is chosen by the builder, not by the linker.** See above; this
is the one that looks like it works until someone measures a binary.

**A locale is a fallback chain, not a name.** `de-AT` needs `de` and the root
under it, so a slice of one locale is never one entry. Measure a generated blob
rather than estimating.

**node's `Intl` is not ECMA-402 alone.** `toLocaleString` on `Date` and
`Number` are the members programs actually reach, and they are declared in
`src/api/` today with a reason that says there is no locale data here. Those
reasons come out as the members are built, and `just ledger` is what says
whether they did.
