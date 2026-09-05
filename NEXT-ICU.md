# Prompt: `Intl`, and the ICU a compiler can slice

Which library, why it is the one node has rather than the smaller one, and the
thing this compiler can do with it that node, bun and deno cannot.

**`Intl` is ICU4C, bound directly.** `runtime/intl.c` is the binding,
`src/build/lower/intl.rs` turns an option bag into an ICU skeleton while
compiling, `src/intl.rs` is what a construction resolved its options to, and
there is no locale table in this repository at all.

**All ten surfaces ECMA-402 has are built.** Sixty members over twenty-one
surfaces in `src/api/intl.rs`, seven of them declared and not built and named
below. The `toLocaleString` members that waited on this are built too: `Date`'s
three, and seven of the eight `Temporal` classes that have instances.

## What every engine actually does

Read off the binaries on this machine rather than remembered:

```
node 26.8.1   143 MB   ICU 78.3, CLDR 48.0, Unicode 17.0, tz 2026c, full data
bun 1.4.0      77 MB   JavaScriptCore, ICU4C, full data
deno 2.9.5    104 MB   V8, ICU4C, *small* data: English only
tsllvm         36 MB   ICU 78.3 vendored, sliced per program
this machine           ICU 78.3, headers and the slicing tools installed
```

None of the three links the system's ICU, none reads its locale data from
anywhere else, and **none uses ICU4X**. Deno is the interesting one: it ships a
filtered ICU4C, which is the slicing this file is about, done once for the
whole runtime rather than per program. It diverges as a result.
`new Intl.NumberFormat("yrl", { notation: "compact", compactDisplay: "long" })
.format(1e6)` is `1 miliãu-ita` in node and here, and `1 million` in deno.

Bun is the proof that binding ICU4C is byte-identical by construction: it
agrees with node on every case that a table generated out of node had to
rediscover, because it is the same implementation over the same data.

## What an option bag becomes

An ICU **skeleton**, at compile time. It is a one-line spelling of a number
format and it is what ECMA-402's options were designed to map onto:

```
{ style: "currency", currency: "EUR", currencySign: "accounting" }
                                    -> currency/EUR sign-accounting
{ notation: "compact", compactDisplay: "long" }        -> compact-long
{ style: "unit", unit: "kilometer-per-hour" }
                              -> unit/kilometer-per-hour unit-width-short
{ minimumFractionDigits: 2, maximumFractionDigits: 5 } -> .00###
{ roundingPriority: "morePrecision",
  maximumFractionDigits: 2, maximumSignificantDigits: 3 }    -> .##/@@@r
```

So currency, unit and compact cost no table here at all. The things that took a
day to find by differential sweep are ICU's to know: that a compact pattern
varies with the plural category, with whether the mantissa has a fraction, with
the sign, with the style and with the currency symbol's spacing group, and that
`fr` writes 1000 as `mille` with no number in the pattern.

**Two defaults differ from ICU's and nothing warns you**, so both are written
into every skeleton. ICU leaves a plain number unrounded where ECMA-402 stops
at three fraction digits, and ICU rounds half to even where ECMA-402 rounds
half away from zero.

A date is the same mechanism with one fork in it, and the standard makes the
two exclusive: a `dateStyle` is CLDR's length pattern read whole, and the field
options are a skeleton `udatpg` turns into a pattern. `ToDateTimeOptions` is
what separates `toLocaleString` from its two halves, and it takes two
questions rather than one: which fields, if written, mean the call has already
said what it wants, and which are added when it has not.

## The thing a JIT cannot do

Any string can reach `new Intl.NumberFormat(x)` in node, so node negotiates the
locale, resolves the options and builds the state on **every construction**.
Here the locale and the options were written at the call, so the answer is the
same formatter every time and it lives in a slot the emitter declares, exactly
as a `bigint` literal's value does. `Const::IntlSlot` is that slot.

200,000 iterations, milliseconds, ours against node's. Every member is faster:

```
co.compare              1 / 5        nf.format                24 / 42
co.resolvedOptions     30 / 179      nf.formatRange           38 / 3721
date.toLocaleString    88 / 5625     nf.formatRangeToParts   125 / 3847
df.format              54 / 102      nf.formatToParts         60 / 211
df.formatRange        133 / 1568     nf.resolvedOptions       15 / 241
df.formatToParts      108 / 226      nfc.resolvedOptions      64 / 288
df.resolvedOptions     73 / 219      num.toLocaleString       75 / 1120
dn.of                 119 / 148      pr.resolvedOptions       21 / 249
dn.resolvedOptions      2 / 67       pr.select                14 / 22
lf.format              20 / 731      pr.selectRange           48 / 2421
lf.formatToParts       53 / 152      rf.format                27 / 40
lf.resolvedOptions      3 / 14       rf.resolvedOptions        6 / 18
new nf+format          84 / 1786     sg.resolvedOptions        3 / 10
new df+format          57 / 3671
new nf dynamic tag    103 / 1771
new df dynamic tag    144 / 4680
```

A tag read out of a request header gets no slot and is opened per call, as
node's is, and the two `dynamic tag` rows are that path. It reuses one
`UFormattedNumber` rather than opening one an iteration, reads ICU's own buffer
rather than copying out of it, and takes an ASCII fast path instead of the
converter.

**Four thread-local tables hold what every call was re-deriving.** A format
re-opened its formatter, re-ran `ResolveLocale` and re-asked ICU for the
numbering system, the preferred calendar and the preferred collation, all of
which are answers about a locale rather than about a call.
`TSI_NUMBER_CACHE`, `TSI_DATE_CACHE` and `TSI_LOCALE_CACHE` hold the first two
and `TSI_ANSWERS` the rest, and the `resolvedOptions` rows above are what that
is worth. Who owns a formatter changes with it: one built from a locale the
compiler could see is shared through a slot and outlives every value that names
it, so `TsNumberFormat`, `TsDateTimeFormat` and `TsPluralRules` each carry an
`owned` flag and close nothing they borrowed. `--rc-check` and the sanitisers
over `examples/conformance/intl*.ts` are what hold that, neither sweep being
able to see it.

## What it is measured against

Generated sweeps, not committed: a program of written-out calls run under this
compiler and under node and diffed. A committed random sweep is a test nobody
can read the failure of. Twelve axes, 147,376 cases:

```
date     Date's three toLocale* over locales x options x stamps   58,656 cases
dtf      Intl.DateTimeFormat option bags                          22,050
parts    formatToParts on the three surfaces that had one         18,120
range    formatRange, formatRangeToParts, selectRange             12,200
keys     -u-ca-, -u-nu-, -u-co-, -u-kn-, -u-kf-                   10,392
reltime  RelativeTimeFormat.formatToParts                          8,640
ro       resolvedOptions on all ten                                6,750
duration DurationFormat.format                                     4,800
durparts DurationFormat.formatToParts                              2,640
drange   DateTimeFormat.formatRangeToParts                         2,400
locale   Intl.Locale over every tag ICU lists                        306
durro    DurationFormat.resolvedOptions                               72
```

`ro` is the one that is not zero: 122 of its cases write `nb-NO`, and every one
of those is the locale-resolution item below. The other eleven are zero
outright.

Five bugs came out of them, all older than the run.
`{ style: "unit", unit: "percent" }` named the percent sign `percentSign`
where node names a part for the style that asked for it and writes `unit`, 480
rows of the parts sweep. Two of the collator's options were read as absent
when written as `false`: `{ numeric: false }` on `de-u-kn-true` sorted `a10`
before `a9`, and `{ caseFirst: "false" }` did nothing at all in `da`, which
puts uppercase first unasked; both changed what `compare` answered and not
only what `resolvedOptions` reported. A relative format grouped its count with
ICU's own default rather than the locale's `minimumGroupingDigits`, so `es`
wrote `hace 1.234,5 años` where node writes `hace 1234,5`. And `Soa` carried a
presence word the runtime never wrote, which is what taught `abi-check` to
count one.

`examples/conformance/intl*.ts` is the committed half, nine files, each
byte-identical to node.

## The named divergences

- **`{ hour: "numeric", hourCycle: "h24" }` in `de-DE` and `fr-FR`.** Both
  engines write `05`, and `resolvedOptions().hour` is `2-digit` here and
  `numeric` in node. What the pattern uses is `HH`, so node is reporting the
  request where this reports the pattern. It needs the hour written without a
  minute beside it, which is why the sweeps above do not carry it.
- **`Intl.NumberFormat` writes an astral-digit exponent that node cannot.**
  Chakma and Adlam number outside the Basic Multilingual Plane and node writes
  the exponent's digits as interleaved surrogate halves. `ROADMAP.md` has it
  and `examples/divergent/intl_astral_exponent.ts` holds both.
- **An option bag has to be written at the call.** That is what makes the
  skeleton a constant, and it is a named divergence in `ROADMAP.md`. A test
  cannot loop over option values in a variable; generate the source instead.
  The locale is an ordinary expression, a tag being something a program reads
  out of a header, and so is a `timeZone`, which reaches no skeleton.

And two refusals, which are not divergences because a refusal is a compile
error naming what it found:

- **`iso8601`** as a calendar. node fills its wide months, its day before the
  era and its narrow era itself rather than through ICU; bun formats it as ICU
  does, which is what this would. `no_iso8601` in `src/build/lower/intl.rs`
  says so at the call.
- **`Intl.Segmenter` and `Segments` in a type position.** Both carry the
  granularity in the type, a word segment having an `isWordLike` the other two
  do not, so neither name stands for one type. The other eight resolve in a
  type annotation to what `new` answers with, `intl_type` being the mapping.

The seven `Todo`s are all on `Intl.Locale`, and all seven answer about what a
locale *has* rather than what it says: `getCalendars`, `getCollations`,
`getHourCycles`, `getNumberingSystems`, `getTimeZones`, `getTextInfo` and
`getWeekInfo`. Each is a different enumeration and three are not keyword lists
at all, the zones being the region's, the text info the script's direction and
the week info three numbers out of the supplemental data.

## What is left, measured

Two sweeps beyond the six, both of which find something. Neither reaches a
formatted string: the first is `resolvedOptions().locale` and the second is the
`source` key of a range's parts.

**Locale resolution, 43 cases of 7,248.** Every locale ICU lists, 906 of them,
through all eight surfaces. Five groups:

```
nb-NO, nb-SJ        ours keeps the region, node answers nb    10  five surfaces
ListFormat + script uz-Cyrl, pa-Arab, sd-Deva, az-Cyrl        10
ListFormat + ff     ours answers the host, node answers ff    14
NumberFormat        lag, lkt, mgo, za: node answers the host   8
en-US-u-va-posix    PluralRules: ours en, node en-u-va-posix   1
```

What sits under it is that ECMA-402's default `localeMatcher` is `best fit`,
which in V8 is ICU's own `LocaleMatcher` rather than the `BestAvailableLocale`
walk `lookup` is, and that V8 asks a different available-locale set per
service. `tsi_best_available` is the walk and `tsi_listed` the set. ICU's C
enumerations are not the discriminator: `unum`, `udat` and `ubrk` each answer
the same 906 that `ures_openAvailableLocales(NULL)` does, and only `ucol` is
its own 145, so reproducing this is reproducing the matcher rather than
picking a better enumeration.

**A range's parts for a currency with three fraction digits, 280 rows of
3,328.** `formatRangeToParts` in `en-US` with `BHD` gives the last fraction
digit `source: "shared"` where node gives the whole fraction `shared` and the
separator `endRange`. `tsi_range_sides` pulls each span's bounds in to the
outermost position a field covers, which is what puts `ar-EG`'s U+061C beside
the separator rather than inside a half; node does not trim at all and reports
ICU's spans as they come. The two agree everywhere the trimming changes
nothing, which is every currency with two fraction digits or none.

## Why not ICU4X

Measured here, everything baked, LTO and `--gc-sections`, output verified
correct in each case:

```
decimal    1.82 MB      datetime     2.94 MB
plurals    1.82 MB      collator     2.99 MB
list       1.87 MB      segmenter    4.03 MB
currency   2.10 MB
```

About 1.8 MB of every row is a floor that is the locale parser and the Rust
runtime rather than locale data.

It is smaller than ICU4C and it is **not node**. Measured at 119 locale tags,
one component at a time: `decimal` agrees exactly, `plurals` differs in 5 (all
`sr-Latn`, a locale-negotiation difference), `list` in 3 (`he`, U+2011 against
U+002D), and `datetime` in **70 of 357 across 38 locales**. That last one is
structural: ICU4X 2.x holds its date patterns as semantic skeleta and derives a
pattern from them, where ECMA-402's `dateStyle` is CLDR's length pattern read
whole. A data slice does not fix it.

A Rust staticlib is also per target, and `--target aarch64-linux-musl` works
today with no Rust in the picture at all.

## Why not a table read out of node

Built, measured and removed. `runtime/intl/gen.mjs` read every locale's data
back through `formatToParts` and wrote `runtime/intl/data.h`, which is exact
for what it covers and costs a day per option group, because every rule ICU
knows has to be rediscovered by a failing differential sweep. `data.h` reached
2.2 MB with currency and compact in it and a compact-using binary 1.13 MB.

It also cannot do `Collator` or `Segmenter` at all: node exposes no way to read
collation weights out of itself.

## The slicing, which is built

Two independent axes. One is built and is the whole weight; the other was
measured and declined. The compiler is in a position node, bun and deno are
not: the API table **is** the surface, so an `Intl.Collator` no program reaches
is statically visible.

**The data, which is 85% of the weight**, and `src/icu.rs` is the package read
and written in Rust rather than by `icupkg`: shelling out to a tool that may
not be installed would put the machine back in the answer, which is what
vendoring took out of it. The rules are that tool's own, read out of
`tools/toolutil/pkgitems.cpp`. `icudt78l.dat` is 33,107,232 bytes and holds
4,305 items:

```
982 root bundles (one per locale)     535 unit/    3.08 MB
618 curr/                             211 supplemental
545 zone/                             177 coll/    3.21 MB
544 region/                           112 rbnf/
542 lang/                              36 brkitr/  3.64 MB
```

A program that writes `"de-DE"` keeps 21 of them. What it costs, `--release`
and measured on this build:

```
console.log("hello world")             39,472 bytes    no ICU at all
one NumberFormat, one locale        2,346,240             21 items
Collator, one locale                2,792,656             27
DateTimeFormat, one locale          4,124,256             36
Segmenter, Japanese                 5,913,824             45
all eight surfaces, one locale      9,129,576             70
a tag read at run time              8,293,632          1,601
--icu=full                         34,417,920          4,305
```

A program that reaches no `Intl` carries none of it, which the first row is:
the package's own `CmnD` header is not in that binary at all.

**It is a dependency closure and not a filter**, and every edge below was found
by a sweep that formatted differently rather than by reading the format.

- A bundle's parent is its name truncated at the last `_`, and `root` where
  there is none. A variant bundle has parents too, so `ja_JP_TRADITIONAL.res`
  is in the closure rather than beside it.
- An alias bundle is 96 bytes holding one `%%ALIAS`, and it is a
  `URES_TABLE16`: skipping that type left `coll/nb.res` unresolved, so
  Norwegian sorted as German while the program ran and said nothing.
- `%%Parent` is a `URES_STRING_V2` and is usually *pooled*, so the pool bundle
  has to be read to see it. `en_GB`'s parent is `en_001`; without it every
  English date lost its month names and still formatted.
- `curr/` is needed by **every** surface, not only by a currency: each ICU
  formatter builds a number format inside itself. A decimal format without it
  fails at `format` and `udat_open` fails outright.
- `rbnf/` is what writes `ja`'s first year of an era as 元年, and `udat_open`
  failed outright without it.
- `nfkc.nrm` is not compiled into the library the way NFC and NFD are, and the
  dictionary break iterators normalise before they look a word up. Without it
  Japanese was one segment rather than four.
- `timezoneTypes.res` holds every BCP-47 keyword type alias whatever its name
  suggests, `gregory` to `gregorian` and `phonebk` to `phonebook`. Without it
  `uloc_toLegacyType` answers the tag back and the option quietly does nothing.
- `res_index.res` is the list ICU reads to know which locales it has.

And the fallback goes **up and never down**: `de` needs `root` and not
`de_DE`. Taking every tag the written one is a prefix of kept 245 English
currency bundles for a program that wrote `en`.

**The code axis was measured and declined.** `unicode/uconfig.h` carries
thirteen switches that compile whole subsystems out. Nine of them link and are
worth **4,136 bytes of 2,374,912, which is 0.17%**, on a `NumberFormat`
program. Three do not link at all: `UCONFIG_NO_COLLATION`, because the shared
locale path calls `ucol_getKeywordValuesForLocale`, and
`NO_FILTERED_BREAK_ITERATION` and `NO_FILE_IO` for a program that reaches every
surface. They are build-time, so per program is not viable and per
configuration with the object cache behind them is; what that would buy is the
0.17%. Do not rebuild this without a number that contradicts it.

**The tiers, which are what `--icu` spells.** A locale written at the call, or
a `const` bound to one, carries that locale and its BCP-47 fallback chain and
nothing else. The no-argument form is the host's and is a named divergence: a
binary built where `LANG=de_DE` and run where `LANG=ja_JP` formats as the slice
it carries. `--icu=de,fr,ja` names a set and `--icu=full` carries the world,
which is what a program reading a locale out of a request header wants.

**ICU is vendored, and that came first.** The link used to be against the
machine's, which happened to be node's version exactly; that was a coincidence
of an up-to-date box and it made a compiled program's output a function of the
machine that compiled it, which is the failure `ROADMAP.md` exists to prevent.
It is now `runtime/vendor/icu/`, beside BoringSSL, raylib and sqlite: 456
translation units from ICU's own `common/sources.txt` and `i18n/sources.txt`,
and `data/icudt78l.dat` reached through an `.incbin` under the name
`U_ICUDATA_ENTRY_POINT` expands to, which is ICU's static data packaging.

The data file is **not per target**: one little-endian `icudt78l.dat` serves
every LE target, unlike a Rust staticlib, which is the answer to the
cross-compilation objection ICU4X could not meet. What it costs is a compiler
of 36 MB, whose packed `runtime/` is 25.9 MB of that, and one cold build of the
library that every later build reads out of the object cache.

## The traps, already paid for

**ECMA-402's tag grammar is stricter than ICU's.** `uloc_forLanguageTag`
accepts `en-GB-oed`, mapping it to `en-GB-oxendict`, and tolerates the empty
subtag in `de-DE-`; both are a `RangeError` in every engine. `tsi_structural`
walks the grammar and is why. Do not replace it with an ICU call.

**Do not do a `BestAvailableLocale` walk for the formatter.** `nb` is an ICU
alias that `ures_openDirect` reports as its own bundle, so a walk of our own
accepts it and the formatter then answered English. The tag goes to ICU as ICU
spells it and ICU's own fallback finds the data, which is what V8 does. The
walk belongs to `supportedLocalesOf` and to `resolvedOptions().locale`, and
nowhere else.

**`ures_openDirect` poisons the bundle cache.** The direct open leaves an
*unresolved* alias in it, and every later `ures_open` of the same locale finds
that entry instead of walking it: asking about `nb` for one surface then made
it answer `root` for the next. One process, one cache, and what a program asks
first is not something the answer may depend on.

**`supportedLocalesOf` is per surface and the signal is a resource key.** `agq`
has `NumberElements` and no `listPattern`, and the plural rules are a mapping
in the supplemental `plurals` bundle rather than a key in each locale's own.
One answer for all three is wrong for every locale that has numbers of its own
and borrows the rest. It is also not the question `resolvedOptions().locale`
asks, which is why `tsi_available` and `tsi_listed` are two functions.

**A currency's fraction digits are ICU's to know.** Where a call writes one
fraction bound and not the other, the skeleton leaves the stem off and
`tsi_currency_precision` finishes it at run time with
`ucurr_getDefaultFractionDigits`, once, behind the slot. Both written, or
neither, is settled while compiling.

**A written `false` is not the absence of an option.** `th` ignores punctuation
unasked, `da` puts uppercase first, and a `kn` or `kf` keyword on the tag sets
an attribute too, so `{ numeric: false }` and `{ caseFirst: "false" }` have to
turn the attribute off rather than leave it where ICU had it. All three travel
as -1 for absent and 0 or 1 for written, which is what `tristate` in
`src/build/lower/intl.rs` is for. Folding the absence into `false` is a bug
`resolvedOptions` reports and `compare` acts on.

**A part is named for the style that asked for it.** ICU reports the `%` of
`{ style: "unit", unit: "percent" }` under the same field a percent style
writes, and node calls the first `unit` and the second `percentSign`.
`tsi_number_namer` reads the style back off the skeleton, which is the
compiler's own answer rather than a second reading of the option bag.

**`tsi_remember` refuses an over-long key or value** rather than truncating,
and `tsi_preferred` writes into the caller's buffer. That shape is the fix for
a bug that cost 282 sweep rows: an earlier version stored and then read its own
table back, so once the table filled every later locale got the fallback, and
`zh-CN` reported `default` and `th-TH` reported `gregory`. Do not simplify it
back.

**The astral exponent is no longer this surface's divergence.** Node writes the
exponent of a scientific format in Chakma and Adlam as unpaired surrogates, ICU
produces the same units, and both encode them as UTF-8 with the halves
replaced, so the printed bytes agree. What differs is `charCodeAt`, because a
string here is UTF-8 and cannot carry an unpaired surrogate:
`String.fromCharCode(0xd804)` is U+FFFD too.

## The order

1. Locale resolution, which is the larger of the two open sweeps above and is
   ICU's `LocaleMatcher` rather than a walk. 43 cases of 7,248.
2. A range's parts for a three-fraction-digit currency, 280 of 3,328.
3. `Intl.Locale`'s seven `get*` members, each a different enumeration.
4. `Date.prototype.toTemporalInstant` and the four `Stats` instant properties,
   which are one mechanism rather than four members: a row in `src/api/` has no
   way to answer a `lib/` class's type, and the loader has no reason to carry
   `Temporal` into a program that never writes the name.
