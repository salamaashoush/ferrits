# Intl over ICU

`Intl` is ICU4C, bound directly: `runtime/intl.c` is the binding,
`crates/ferrits/src/build/lower/intl.rs` turns an option bag into an ICU
skeleton while compiling, `crates/ferrits/src/intl.rs` records what a
construction resolved its options to, and there is no locale table in this
repository at all. ICU4C is the library node, bun and deno all bundle, so the
answer is node's by construction rather than by a measurement retaken every
release. What this compiler does with it that a JIT cannot is build the
formatter once for the program and slice the 33 MB data package down to the
items the program's locales reach, so a program that formats a number in one
locale carries 21 of ICU's 4,305 items. All ten surfaces ECMA-402 has are
built, sixty members over twenty-one surfaces in
`crates/ferrits/src/api/intl.rs`, with seven declared and not built, all on
`Intl.Locale`.

## Why ICU4C, and why not the alternatives

Read off the binaries on this machine rather than remembered:

```
node 26.10.0  143 MB   ICU 78.3, CLDR 48.0, Unicode 17.0, tz 2026c, full data
bun 1.4.0      77 MB   JavaScriptCore, ICU4C, full data
deno 2.9.5    104 MB   V8, ICU4C, small data: English only
ferrits         36 MB   ICU 78.3 vendored, sliced per program
```

None of the three links the system's ICU and none uses ICU4X. Deno ships a
filtered ICU4C, which is the slicing below done once for the whole runtime
rather than per program, and it diverges as a result: `new
Intl.NumberFormat("yrl", { notation: "compact", compactDisplay: "long"
}).format(1e6)` is `1 miliãu-ita` in node and here, and `1 million` in deno.
Bun is the proof that binding ICU4C is byte-identical by construction: it
agrees with node on every case a table generated out of node had to
rediscover, because it is the same implementation over the same data.

**ICU4X** was measured and declined. Everything baked, LTO and
`--gc-sections`, output verified correct in each case, a binary is 1.82 MB for
decimals or plurals, 1.87 for lists, 2.10 for currency, 2.94 for dates, 2.99
for the collator and 4.03 for the segmenter, about 1.8 MB of every row being
the locale parser and the Rust runtime rather than data. It is smaller than
ICU4C and it is not node: at 119 locale tags, `decimal` agrees exactly,
`plurals` differs in 5, `list` in 3, and `datetime` in 70 of 357 across 38
locales. That last one is structural, since ICU4X 2.x holds its date patterns
as semantic skeleta and derives a pattern from them, where ECMA-402's
`dateStyle` is CLDR's length pattern read whole, so no data slice fixes it. A
Rust staticlib is also per target, where one little-endian `icudt78l.dat`
serves every LE target.

**A table read out of node** was built, measured and removed. A generator read
every locale's data back through `formatToParts` and wrote a header that was
exact for what it covered and cost a day per option group, every rule ICU knows
having to be rediscovered by a failing differential sweep. It reached 2.2 MB
with currency and compact in it. And it could not do `Collator` or `Segmenter`
at all, node exposing no way to read collation weights out of itself.

**The library is vendored**, under `runtime/vendor/icu/` beside BoringSSL,
raylib and sqlite: 456 translation units from ICU's own `common/sources.txt`
and `i18n/sources.txt`, and `data/icudt78l.dat` reached through an `.incbin`
under the name `U_ICUDATA_ENTRY_POINT` expands to, which is ICU's static data
packaging. The link used to be against the machine's ICU, which happened to be
node's version exactly, and that made a compiled program's output a function
of the machine that compiled it. What vendoring costs is a compiler of 36 MB,
of which the packed `runtime/` is 25.9, and one cold build of the library that
every later build reads out of the object cache.

## An option bag becomes a skeleton

An ICU skeleton is a one-line spelling of a number format and is what
ECMA-402's options were designed to map onto, so the mapping happens at
compile time:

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

Currency, unit and compact cost no table here. The things a differential sweep
took a day to find are ICU's to know: that a compact pattern varies with the
plural category, with whether the mantissa has a fraction, with the sign, with
the style and with the currency symbol's spacing group, and that `fr` writes
1000 as `mille` with no number in the pattern. Two defaults differ from ICU's
and both are written into every skeleton: ICU leaves a plain number unrounded
where ECMA-402 stops at three fraction digits, and ICU rounds half to even
where ECMA-402 rounds half away from zero. Where a call writes one fraction
bound and not the other for a currency, the skeleton leaves the stem off and
`tsi_currency_precision` finishes it at run time with
`ucurr_getDefaultFractionDigits`, once, behind the slot.

A date is the same mechanism with one fork the standard makes exclusive: a
`dateStyle` is CLDR's length pattern read whole, and the field options are a
skeleton `udatpg` turns into a pattern. `ToDateTimeOptions` separates
`toLocaleString` from its two halves and asks two questions, which fields mean
the call has said what it wants and which are added when it has not.

A written `false` is not the absence of an option. `th` ignores punctuation
unasked, `da` puts uppercase first, and a `kn` or `kf` keyword on the tag sets
an attribute too. So `{ numeric: false }` and `{ caseFirst: "false" }` have to
turn the attribute off rather than leave it where ICU had it. All three travel
as -1 for absent and 0 or 1 for written, which is `tristate` in the lowering,
and folding the absence into `false` changed what `compare` answered. A part is
named for the style that asked for it. ICU reports the `%` of `{ style: "unit",
unit: "percent" }` under the same field a percent style writes, and node calls
the first `unit` and the second `percentSign`. `tsi_number_namer` reads the
style back off the skeleton.

This is what makes the option bag a compile-time constant, and it is why the
bag has to be written at the call. `new Intl.NumberFormat(tag, opts)` with
`opts` in a variable is a compile error naming the option it could not read,
where node takes either; that is the same rule every options bag here follows
and it is a named divergence in [contract.md](contract.md). The locale itself
is an ordinary expression, a tag being something a program reads out of a
header, and so is a `timeZone`, which reaches no skeleton.

## The formatter lives in a slot

Any string can reach `new Intl.NumberFormat(x)` in node, so node negotiates
the locale, resolves the options and builds the state on every construction,
3.3 microseconds of it against 0.21 to format with the result. Here the locale
and the options were written at the call, so the answer is the same formatter
every time and it lives in a slot the emitter declares, `Const::IntlSlot`,
exactly as a `bigint` literal's value does. 200,000 iterations, milliseconds,
this compiler against node, every member faster:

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
node's is; the two `dynamic tag` rows are that path, which reuses one
`UFormattedNumber`, reads ICU's own buffer rather than copying out of it, and
takes an ASCII fast path instead of the converter. Four thread-local tables
hold what every call was re-deriving: `TSI_NUMBER_CACHE`, `TSI_DATE_CACHE` and
`TSI_LOCALE_CACHE` hold formatters and `TSI_ANSWERS` the numbering system,
preferred calendar and preferred collation, which are answers about a locale
rather than a call. Who owns a formatter changes with it: one built from a
locale the compiler could see is shared through a slot and outlives every value
that names it, so `TsNumberFormat`, `TsDateTimeFormat` and `TsPluralRules` each
carry an `owned` flag and close nothing they borrowed, which `--rc-check` and
the sanitisers over `tests/conformance/intl*.ts` hold.

## The slice

The API table is the surface, so an `Intl.Collator` no program reaches is
statically visible, and the data is 85% of the weight. `crates/ferrits/src/icu.rs`
reads and writes ICU's own package format in Rust rather than shelling out to
`icupkg`, because a tool that may not be installed would put the machine back
in the answer; its rules are that tool's own, read out of ICU's
`pkgitems.cpp`. `icudt78l.dat` is 33,107,232 bytes and 4,305 items: 982 root
bundles, 618 under `curr/`, 545 `zone/`, 544 `region/`, 542 `lang/`, 535
`unit/`, 211 supplemental, 177 `coll/`, 112 `rbnf/` and 36 `brkitr/`. What a
program carries, `--release`:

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

A program that reaches no `Intl` carries none of it; the package's own header
is not in that binary. `--icu` spells the tiers. A locale written at the call or bound to a `const`
carries that locale and its BCP-47 fallback chain. The no-argument form is the
host's, which is a named divergence: a binary built where `LANG=de_DE` and run
where `LANG=ja_JP` formats as the slice it carries. `--icu de,fr,ja` names a
set, and `--icu full` carries the world, which is what a program reading a
locale out of a request header wants.

The slice is a dependency closure and not a filter, and every edge was found
by a sweep that formatted differently. A bundle's parent is its name truncated
at the last `_`, and `root` where there is none. An alias bundle is 96 bytes
holding one `%%ALIAS` in a `URES_TABLE16`, and skipping that type left
`coll/nb.res` unresolved, so Norwegian sorted as German and said nothing.
`%%Parent` is usually pooled, so the pool bundle has to be read to see that
`en_GB`'s parent is `en_001`, without which every English date lost its month
names and still formatted. `curr/` is needed by every surface, each ICU
formatter building a number format inside itself, and `rbnf/` writes `ja`'s
first year of an era as 元年. `nfkc.nrm` is not compiled into the library the
way NFC and NFD are, and the dictionary break iterators normalise before they
look a word up, so Japanese was one segment rather than four without it.
`timezoneTypes.res` holds every BCP-47 keyword type alias whatever its name
suggests, and `res_index.res` is the list ICU reads to know which locales it
has. The fallback goes up and never down: `de` needs `root` and not `de_DE`,
and taking every tag the written one is a prefix of kept 245 English currency
bundles for a program that wrote `en`. Both edges are the bundle's own to
claim, read from its attribute bits: a supplemental table such as
`metadata.res` is opened without fallback and is not built against the pool,
and giving it a parent anyway put the main tree's `root.res` and `pool.res`,
293 KB, in a program that only compares strings.

One item is rewritten rather than kept whole. `coll/root.res` is 342 KB, and
243 KB of it is `UCARules`, the root collation as rule text, which only
`getRules` reads; a collator opens the compiled table. The slicer takes the
string out of the bundle's sixteen-bit area and moves every offset past it
down by a multiple of sixteen bytes, which keeps the compiled tables after it
aligned. `tests/conformance/collation_types_sliced.ts` reads every collation
type the root carries out of the rewritten bundle. A `normalize` written as
NFC or NFD at the call takes `ts_str_canonical`, whose tables are compiled
in, so only a compatibility form or one chosen as the program runs carries
`nfkc.nrm`.

The code axis was measured and declined. `uconfig.h` carries thirteen switches
that compile whole subsystems out; nine of them link and are worth 4,136 bytes
of 2,374,912, which is 0.17%, on a `NumberFormat` program, and three do not
link at all for a program that reaches every surface.

## What it is measured against

Generated sweeps, not committed, because a committed random sweep is a test
nobody can read the failure of: a program of written-out calls run under this
compiler and under node and diffed. Twelve axes, 147,376 cases:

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

Eleven are zero outright and `ro` has 122 cases under `nb-NO`, which is the
locale-resolution item below. `tests/conformance/intl*.ts` is the committed
half, nine files, each byte-identical to node.

Three rules the sweeps taught are load-bearing. ECMA-402's tag grammar is
stricter than ICU's: `uloc_forLanguageTag` accepts `en-GB-oed` and tolerates
`de-DE-`, both a `RangeError` in every engine, so `tsi_structural` walks the
grammar itself. The formatter takes the tag as ICU spells it and ICU's own
fallback finds the data, which is what V8 does; a `BestAvailableLocale` walk
of this project's own accepted `nb`, an alias `ures_openDirect` reports as its
own bundle, and the formatter then answered English. The walk belongs to
`supportedLocalesOf` and `resolvedOptions().locale` only, and it is per surface
with a resource key as the signal, because `agq` has `NumberElements` and no
`listPattern`. And `ures_openDirect` poisons the bundle cache with an
unresolved alias, so asking about `nb` for one surface once made it answer
`root` for the next.

## Divergences, named

`{ hour: "numeric", hourCycle: "h24" }` in `de-DE` and `fr-FR`: both engines
write `05`, and `resolvedOptions().hour` is `2-digit` here and `numeric` in
node, because the pattern the hour cycle selects is `HH` and node reports the
request where this reports the pattern. And the option bag written at the
call, above.

`Intl.NumberFormat` in Chakma and Adlam, which number outside the Basic
Multilingual Plane, is no longer one. ICU writes a scientific exponent's digits
as interleaved surrogate halves, and a string here holds a lone half as the
three bytes WTF-8 gives it, so the string is the one node hands over and
`charCodeAt` reads the same units (`tests/conformance/intl_astral_exponent.ts`).

Two refusals are decisions. The `iso8601` calendar, whether written as
`-u-ca-iso8601` or as an option: CLDR gives it patterns and almost none of the
names they ask for, and node fills those in itself rather than through ICU,
where bun formats it as ICU does, which is what this would, so the answer is
to stop and say so. And `Intl.Segmenter` and `Segments` in a type position,
because both carry the granularity in the type, a word segment having an
`isWordLike` the other two do not; the other eight surfaces resolve in an
annotation to what `new` answers.

## What is left, measured

Locale resolution, 43 cases of 7,248: every locale ICU lists through all eight
surfaces. `nb-NO` keeps its region here and node answers `nb`; `ListFormat`
with a script (`uz-Cyrl`, `pa-Arab`) or with `ff` answers the host here;
`NumberFormat` for `lag`, `lkt`, `mgo` and `za` answers the host in node. Under
it is that ECMA-402's default `localeMatcher` is `best fit`, which in V8 is
ICU's own `LocaleMatcher` rather than the `BestAvailableLocale` walk, and V8
asks a different available-locale set per service; reproducing this is
reproducing the matcher.

A range's parts for a currency with three fraction digits, 280 rows of 3,328:
`formatRangeToParts` in `en-US` with `BHD` gives the last fraction digit
`source: "shared"` where node gives the whole fraction `shared`. The trimming
that puts `ar-EG`'s U+061C beside the separator rather than inside a half is
what differs, and the two agree everywhere it changes nothing.

`Intl.Locale`'s seven `get*` members are declared and not built:
`getCalendars`, `getCollations`, `getHourCycles`, `getNumberingSystems`,
`getTimeZones`, `getTextInfo` and `getWeekInfo`. Each is a different
enumeration and three are not keyword lists at all, the zones being the
region's, the text info the script's direction and the week info three numbers
out of the supplemental data.
