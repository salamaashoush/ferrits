# Prompt: `Intl`, and the locale data a compiler can choose

Which versions have to match, why the platform's copy is the wrong source
however convenient it is, and the thing this compiler can do that node cannot.

**`Intl.NumberFormat` is built**, and so is
`Number.prototype.toLocaleString` over it. What that took is the section below;
the rest of this file is what was read before designing against it, and the
seven surfaces still to build.

## What the number half turned out to be

Not ICU4X, and not a slice. The data is read **out of node**, by
`runtime/intl/gen.mjs` through `formatToParts`, and written as C:
`runtime/intl/data.h`. Three things fell out of measuring it.

**The whole world is 44 KB.** 869 locales share 84 distinct records, because a
locale's numbers are ten small values: two separators, four sign affixes, three
group sizes and the ten digits. `icu4x_DecimalFormatter_create_with_manual_data`
takes exactly those, which is ICU4X agreeing. So there is nothing to slice,
no `--icu` flag for this half, and **the divergence this file predicted for the
system locale does not happen**: the host's locale is read at run time because
every locale is carried. It comes back for `datetime`, `collator` and
`segmenter`, which are 57M of the 61M.

**Node is a better source than CLDR.** The contract says the observable result
is node's. Reading CLDR would put a second implementation of ICU's own
resolution between the data and the answer, which is where every engine that
has tried it drifts; reading node makes the answer node's by construction. The
generator runs by hand, like `just ledger`, and what it writes is committed, so
a build reads the header and never node. A diff in that header after a node
upgrade is a locale whose output moved, which is the only warning there is.

**The rounding reads the shortest decimal, not the exact one.** A double's
exact expansion and the shortest decimal that reads back as it are different
numbers: 0.1 is really 0.1000000000000000055511151231257827, and `ceil` at two
places answers 0.11 for one and 0.1 for the other. ICU rounds the shortest, so
this does. `tsi_shortest_digits` is Dragonbox and was already there.

Measured at 163,780 formatted values over every locale and every option:
163,764 are node's. The sixteen are node writing lone surrogates for an
exponent in Chakma and Adlam digits, which is a bug in node and is in
`examples/divergent/intl_astral_exponent.ts`.

**The price is that an options bag has to be written at the call.** That is the
same rule `fs` and `TextDecoder` follow and it is what makes the resolution
compile-time work, which is the whole reason this is a builtin type: node
negotiates the locale, resolves the options and builds the state on every
construction. `ROADMAP.md` carries it as a named divergence.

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

## ICU4X against node, component by component

Measured rather than assumed, because "same CLDR version" is not the same
answer. ICU4X 2.3.0's baked data says it was generated from **CLDR 48.2.1 and
ICU release-78.1rc**; node 26.8.1 reports CLDR 48.0 and ICU 78.3. Close, and
not the same pin.

The check is 119 locale tags against node, one component at a time,
`scratchpad/cmp-icu` on this machine's `icu_*` crates against `node -e` on the
same inputs:

```
decimal    714 values     0 differ
plurals   1428 values     5 differ    all sr-Latn
list      1428 values     3 differ    all he
datetime   357 values    70 differ    38 locales
```

**`decimal` is exact**, which is the component `NumberFormat`,
`Number.prototype.toLocaleString` and every grouped number rest on. Six values
each across 119 locales, including `ar-EG`'s Arabic-Indic digits and `hi-IN`'s
lakh grouping, and every one of them is node's byte for byte.

**`he`'s list pattern differs by one character.** ICU4X writes U+2011
NON-BREAKING HYPHEN in `x1 ו‑x2` and node writes U+002D. One data point rather
than a class, and it is what a divergence in this area looks like: invisible
in a terminal and exact in a test.

**`sr-Latn` is not a data drift, it is locale negotiation, and this is the
trap.** ICU4X answers the root's plural rules for `sr-Latn` and node answers
Serbian's. ECMA-402 resolves a tag by removing subtags from the right until
something is available, so `sr-Latn` finds `sr`; ICU4X's own fallback keeps a
script that is not the language's likely one and lands on the root. Neither is
wrong for what it is, and only one of them is the standard. **So the compiler
does ECMA-402's `BestAvailableLocale` itself and hands ICU4X a tag it has
already settled.** `sr-Cyrl` works either way, which is exactly how a bug like
this stays hidden.

**`datetime` is 20% different and the reason is structural.** ICU4X 2.x holds
its date patterns as *semantic skeleta*, `DatetimePatternsDateGregorianV1`
keyed by a field set and a length, and derives a pattern from them.
ECMA-402's `dateStyle` is CLDR's `dateFormats.{full,long,medium,short}`, read
whole. They are different questions and they answer differently: `am` writes
`3 ሴፕቴምበር 2026` in node and `ሴፕቴምበር 3 2026` here, `en-CA`'s short date is
`2026-09-03` against `26-9-3`, and `bg` differs by a U+202F where node has a
space. Thirty-eight locales of 119.

That is not something a data slice fixes, so **`Intl.DateTimeFormat` cannot
take its patterns from `icu_datetime`**, whatever else this uses ICU4X for.
Its source has to be the one node reads, which is CLDR's own `dateFormats`,
`timeFormats` and `availableFormats`. The next session decides whether that
means vendoring `cldr-json` at node's tag for the datetime half alone or for
all of it; the three components above make the case that ICU4X is enough where
it agrees, and this one makes the case that agreeing has to be checked per
component rather than assumed from a version number.

## What linking ICU4X would cost, measured

`scratchpad/spike-icu` is `crate-type = ["staticlib"]` around `icu_capi` with
`compiled_data`, every component and `experimental`. An `extern crate` line is
load-bearing: without it edition 2021 drops the unused dependency and the
archive is 7 MB of Rust runtime with none of ICU in it.

```
archive                             25,666,238    881 icu4x_ symbols
empty C program, --gc-sections          15,616
parse a Locale                       1,850,392
...and format one decimal            1,916,216
...a Collator instead                3,105,232
tsllvm hello world, --release           72,304
```

So `--gc-sections` does drop what is unused, and what a program that formats
one number *uses* is 1.9 MB against 72 KB. The locale parser is nearly all of
it, and a program whose locale was settled at compile time would not need one.

Against that: a Rust staticlib is per target, and `--target
aarch64-linux-musl` works today with no Rust in the picture at all, `zig cc`
carrying the headers and the libc. Adding one would put a Rust toolchain and a
cross-built archive per target between this compiler and a target it already
supports.

**And ICU4X models the data the way a compiler would want to emit it.**
`icu4x_DecimalFormatter_create_with_manual_data_mv1` takes ten values: two
sign affixes each side, the two separators, three group sizes and the ten
digits. The whole world's decimal symbols are 2,307 bytes over 273 identifiers
and 48 unique structs, which the baked data says out loud. There is nothing to
slice there and nothing that needs a library at run time: the compiler resolves
the locale, emits the ten values, and `runtime/` formats.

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

**The precision is not enough for `ZonedDateTime`, and that is measured.**
`ZoneNameTimestamp` is *quarter-hours* since the epoch and says so itself: "As
this type is only used for time zone name resolution, it does not store a
full-precision timestamp internally". Its `epoch_seconds` carries a fixup table
for exactly nine historical transitions that do not land on a quarter hour.

The IANA database has rather more than nine. Counted from
`/usr/share/zoneinfo` with `zdump -V`, tzdata 2026c:

```
all transitions   221085    off a quarter hour   963
1970 and later    210894    off a quarter hour   185
```

`America/Goose_Bay` changed at one minute past the hour through the 1980s and
`Africa/Monrovia` has a transition at 00:44:30 in 1972. Rounded to a quarter
hour, a program asking for the offset an hour either side of one of those gets
a different answer here than in node, silently, which is the failure the
contract exists to refuse.

**So the tz half does not use ICU4X.** Read TZif directly: RFC 8536,
`/usr/share/zoneinfo`, pinned to node's `process.versions.tz`. It is a header,
a sorted transition array, a type table and a POSIX rule string for beyond the
last transition, and the lookup is a binary search. No dependency, exact, and
`runtime/` stays C.

That decouples the two halves entirely: **Temporal can be finished without the
ICU decision at all**, and `Intl` picks up ICU4X on its own schedule.
(`Intl.DateTimeFormat`'s `timeZone` option then reads the same TZif tables.)

`decimal`, `plurals` and `list` are the same story at every locale, so
`NumberFormat`, `PluralRules` and `ListFormat` need no slicing either.

**Slicing is for four components**: `datetime`, `locale`, `segmenter` and
`collator`, which are 57M of the 61M. Those are the ones where a program that
writes `"de-DE"` should carry `de-DE` and nothing else, and the ones the
`--icu` flags exist for.

## The order

**1. The time zone half is done and it took none of this.** `ZonedDateTime` is
built, `Temporal` is 204 of 243 in `es/LEDGER.md`, and the data is
`lib/temporal/tzif.ts` reading `/usr/share/zoneinfo` as RFC 8536 rather than
anything ICU4X carries. The quarter-hour finding below is why.

**2. `NumberFormat` is done**, with `Number.prototype.toLocaleString` over it,
and it took none of this either: the data came out of node. What that settles
for the rest is the *method* rather than the answer, because the components
differ. `plurals` and `list` are the same shape as `decimal` and should go the
same way; `datetime` is the one this file measured a 20% disagreement on and
needs CLDR's own length patterns; `collator` and `segmenter` are Unicode's
tables rather than CLDR's and are the two where a library is worth its weight.

**3. The rest, in the order programs reach for them**: `PluralRules` and
`ListFormat`, which need no slicing and no dependency, then `DateTimeFormat`,
then `RelativeTimeFormat` and `DisplayNames`, then `Collator` and `Segmenter`.

**4. The `toLocaleString` members that wait on each.** `Number`'s is built.
`Date`'s three wait on `DateTimeFormat`, `BigInt`'s waits on a formatter that
takes something wider than a double, `Array`'s calls whichever member the
element type has, and the eight Temporal classes wait on `DateTimeFormat` too.
`es/LEDGER.md` counts each and the count is how this is measured, not a grep.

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
