# Prompt: `Intl`, and the ICU a compiler can slice

Which library, why it is the one node has rather than the smaller one, and the
thing this compiler can do with it that node, bun and deno cannot.

**`Intl` is ICU4C, bound directly.** `runtime/intl.c` is the binding,
`src/build/lower/intl.rs` turns an option bag into an ICU skeleton while
compiling, and there is no locale table in this repository at all.

## What every engine actually does

Read off the binaries on this machine rather than remembered:

```
node 26.8.1   143 MB   ICU 78.3, CLDR 48.0, Unicode 17.0, tz 2026c, full data
bun 1.4.0      77 MB   JavaScriptCore, ICU4C, full data
deno 2.9.5    104 MB   V8, ICU4C, *small* data: English only
tsllvm       53.9 MB   ICU 78.3 vendored, sliced per program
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

## The thing a JIT cannot do

Any string can reach `new Intl.NumberFormat(x)` in node, so node negotiates the
locale, resolves the options and builds the state on **every construction**.
Here the locale and the options were written at the call, so the answer is the
same formatter every time and it lives in a slot the emitter declares, exactly
as a `bigint` literal's value does. `Const::IntlSlot` is that slot.

200,000 iterations, quiet machine:

| | tsllvm | node | bun |
|---|---|---|---|
| construct a `NumberFormat` and format | **61 ms** | 1,874 | 1,362 |
| `toLocaleString` | **68 ms** | 1,181 | 1,317 |
| `format`, formatter hoisted | **28 ms** | 53 | 32 |
| `ListFormat.format` | **29 ms** | 66 | 39 |
| `PluralRules.select` | **38 ms** | 44 | 35 |

A tag read out of a request header gets no slot and is opened per call, as
node's is. The per-call path also reuses one `UFormattedNumber` rather than
opening one an iteration, reads ICU's own buffer rather than copying out of it,
and takes an ASCII fast path instead of the converter.

## What it is measured against

Generated sweeps, not committed: a program of written-out calls run under this
compiler and under node and diffed. A committed random sweep is a test nobody
can read the failure of.

```
numbers,  20 option sets x every locale     399,740 values   0 differences
currency, every code x every locale       1,849,056 values   0 differences
compact,  every magnitude x every style   5,802,313 values   0 differences
```

`examples/conformance/intl.ts` is the committed half and is byte-identical to
node with currency, unit, compact, `currencyDisplay: "name"` and
`roundingPriority` in it.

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

Two independent axes, both confirmed on this machine, and the compiler is in a
position node, bun and deno are not: the API table **is** the surface, so an
`Intl.Collator` no program reaches is statically visible.

**The data, which is 85% of the weight**, and `src/icu.rs` is the package read
and written in Rust rather than by `icupkg`: shelling out to a tool that may
not be installed would put the machine back in the answer, which is what
vendoring took out of it. The rules are that tool's own, read out of
`tools/toolutil/pkgitems.cpp`. `icudt78l.dat` holds 4,305 items:

```
982 root bundles (one per locale)     535 unit/    3.08 MB
618 curr/                             211 supplemental
545 zone/                             177 coll/    3.21 MB
544 region/                           112 rbnf/
542 lang/                              36 brkitr/  3.64 MB
```

A program that writes `"de-DE"` keeps 21 of them. What it costs is the whole
of the point:

```
console.log("hello world")                    39,400 bytes, no ICU at all
one NumberFormat, one locale               2,275 KB   21 items,  0.99 MB
Collator, one locale                       2,727 KB   25 items,  1.93 MB
DateTimeFormat, one locale                 3,887 KB   29 items,  1.36 MB
Segmenter, Japanese                        5,759 KB   43 items,  4.62 MB
all eight surfaces, one locale             8,875 KB   65 items,  6.18 MB
a tag read at run time                     8,087 KB 1,601 items, 6.66 MB
--icu=full                                33,595 KB 4,305 items, 31.57 MB
```

**It is a dependency closure and not a filter**, and every edge below was found
by a sweep that formatted differently rather than by reading the format.

- A bundle's parent is its name truncated at the last `_`, and `root` where
  there is none.
- An alias bundle is 96 bytes holding one `%%ALIAS`, and it is a
  `URES_TABLE16`: skipping that type left `coll/nb.res` unresolved, so
  Norwegian sorted as German while the program ran and said nothing.
- `%%Parent` is a `URES_STRING_V2` and is usually *pooled*, so the pool bundle
  has to be read to see it. `en_GB`'s parent is `en_001`; without it every
  English date lost its month names and still formatted.
- `curr/` is needed by **every** surface, not only by a currency: each ICU
  formatter builds a number format inside itself. A decimal format without it
  fails at `format` and `udat_open` fails outright.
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

**The code is the axis still open.** `unicode/uconfig.h` carries thirteen
switches that compile whole subsystems out: `UCONFIG_NO_COLLATION`, `NO_BREAK_ITERATION`, `NO_FORMATTING`,
`NO_REGULAR_EXPRESSIONS`, `NO_TRANSLITERATION`, `NO_NORMALIZATION`,
`NO_CONVERSION`, `NO_IDNA`, `NO_MF2`, `NO_FILTERED_BREAK_ITERATION`,
`NO_LEGACY_CONVERSION`, `NO_SERVICE`, `NO_FILE_IO`, and `UCONFIG_ONLY_COLLATION`
beside them. These are build-time, so per program is not viable and per
configuration with a cache is; the runtime is already cached by hash under
`~/.cache/tsllvm/runtime/<hash>/`.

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
of 53.9 MB rather than 37.9, the package deflating to 12.16 MB and the sources
to 3.64, and one cold build of 34 seconds that every later build reads out of
the object cache. A program that reaches no `Intl` pays none of it: `hello.ts`
is 72,304 bytes and links no ICU member at all.

## The traps, already paid for

**ECMA-402's tag grammar is stricter than ICU's.** `uloc_forLanguageTag`
accepts `en-GB-oed`, mapping it to `en-GB-oxendict`, and tolerates the empty
subtag in `de-DE-`; both are a `RangeError` in every engine. `tsi_structural`
walks the grammar and is why. Do not replace it with an ICU call.

**Do not do a `BestAvailableLocale` walk for the formatter.** `nb` is an ICU
alias that `ures_openDirect` reports as its own bundle, so a walk of our own
accepts it and the formatter then answered English. The tag goes to ICU as ICU
spells it and ICU's own fallback finds the data, which is what V8 does. The
walk belongs to `supportedLocalesOf` and nowhere else.

**`supportedLocalesOf` is per surface and the signal is a resource key.** `agq`
has `NumberElements` and no `listPattern`, and the plural rules are a mapping
in the supplemental `plurals` bundle rather than a key in each locale's own.
One answer for all three is wrong for every locale that has numbers of its own
and borrows the rest.

**A currency's fraction digits are ICU's to know.** Where a call writes one
fraction bound and not the other, the skeleton leaves the stem off and
`tsi_currency_precision` finishes it at run time with
`ucurr_getDefaultFractionDigits`, once, behind the slot. Both written, or
neither, is settled while compiling.

**An option bag has to be written at the call.** That is what makes the
skeleton a constant, and it is a named divergence in `ROADMAP.md`. A test
cannot loop over option values in a variable; generate the source instead.

**The astral exponent is no longer this surface's divergence.** Node writes the
exponent of a scientific format in Chakma and Adlam as unpaired surrogates, ICU
produces the same units, and both encode them as UTF-8 with the halves
replaced, so the printed bytes agree. What differs is `charCodeAt`, because a
string here is UTF-8 and cannot carry an unpaired surrogate:
`String.fromCharCode(0xd804)` is U+FFFD too.

## The order

1. The code axis of `--icu`: the `uconfig.h` switches, per configuration with
   the object cache behind them. The data axis is built and is above.
2. `formatToParts` and `resolvedOptions` on the built surfaces.
   `unumf_resultAsValue` plus `ufmtval_nextPosition` gives the parts with their
   field types, and `src/api/record.rs` is where a `{ type, value }` goes.
3. The `toLocaleString` members that waited on `DateTimeFormat`: `Date`'s
   three, and one on each of the nine `Temporal` classes.
