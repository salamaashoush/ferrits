// tsc-diverges: TS2769 -- two option values `tsc` has not caught up with and
// node takes. `{ collation: "bogus" }` is well-formed BCP-47 and no collation,
// which the standard says to drop rather than refuse, and TypeScript types the
// option as the set of names ICU has; and `roundingPriority` reaches
// `PluralRules` in every engine, where `PluralRulesOptions` has no such key.
//
// `resolvedOptions`, the one member here whose *shape* the call decides.
//
// `{ style: "currency" }` answers three keys a decimal format does not have,
// a `dateStyle` answers one where the field options answer six, and a
// significant-digit bound takes the fraction pair away. So there is no record
// for it in `src/api/record.rs` and no fixed layout at all: the field list is
// built where the options were written and interned per call site, exactly as
// an object literal's is. `src/intl.rs` is that rule.
//
// **Nearly every value is settled while compiling.** `style`, `notation`, the
// digit bounds and the rest are constants the emitter stores. What ICU decides
// is the locale, the numbering system, the calendar, the time zone, the hour
// cycle, a currency's own fraction digits and the fields the date pattern
// kept, and each of those is one helper call.
//
// The locale is `ResolveLocale`'s answer and not the tag: `new Intl.Collator
// ("de-DE")` reports `de` because there is no `coll/de_DE`, where
// `new Intl.NumberFormat("de-DE")` reports the tag. Two rules go with it.
// An option the data does not have changes nothing, and one that says
// something else than the tag takes the key *off* rather than replacing it,
// which is why `th-TH-u-nu-thai` with `{ numberingSystem: "arab" }` reports
// `th-TH`.
//
// Three shapes are refused by name rather than guessed at, each because the
// *keys* would be the pattern's rather than the call's: a written `calendar`,
// a `dayPeriod` beside an `hour`, and a formatter this compiler cannot trace
// back to its construction.

// The four whose shape never varies.
console.log(JSON.stringify(new Intl.ListFormat("en-US").resolvedOptions()));
console.log(JSON.stringify(new Intl.ListFormat("de-DE", { type: "disjunction", style: "narrow" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.Segmenter("en").resolvedOptions()));
console.log(JSON.stringify(new Intl.Segmenter("ja-JP", { granularity: "word" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.RelativeTimeFormat("en-US").resolvedOptions()));
console.log(JSON.stringify(new Intl.RelativeTimeFormat("ar-EG", { style: "short", numeric: "auto" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DisplayNames("en", { type: "region" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DisplayNames("fr-FR", { type: "language", languageDisplay: "standard", style: "short", fallback: "none" }).resolvedOptions()));

// The collator, whose three attribute options are read back off ICU rather
// than folded: `th` ignores punctuation without being asked, and `numeric` and
// `caseFirst` reach a collator through the locale's `kn` and `kf` keywords as
// well as through the option bag. `collation` is the one key an option may add
// to the locale.
console.log(JSON.stringify(new Intl.Collator("de-DE").resolvedOptions()));
console.log(JSON.stringify(new Intl.Collator("th").resolvedOptions()));
console.log(JSON.stringify(new Intl.Collator("zh-CN").resolvedOptions()));
console.log(JSON.stringify(new Intl.Collator("de", { collation: "phonebk" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.Collator("de-DE-u-co-phonebk").resolvedOptions()));
console.log(JSON.stringify(new Intl.Collator("de-u-kn-true").resolvedOptions()));
console.log(JSON.stringify(new Intl.Collator("de", { usage: "search", sensitivity: "base", numeric: true, caseFirst: "upper", ignorePunctuation: true }).resolvedOptions()));
console.log(JSON.stringify(new Intl.Collator("en", { collation: "bogus" }).resolvedOptions()));

// The number format, where the digit rules decide which of the two pairs is
// reported. Only significant digits answers the significant pair; only
// fraction digits answers the other; a compact number that wrote neither
// answers *both*, at 0 to 0 and 1 to 2, under a `roundingPriority` the call
// never asked for. A currency's own count is ICU's, so that pair is read at
// run time.
console.log(JSON.stringify(new Intl.NumberFormat("de-DE").resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("ar-EG").resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { style: "percent" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { style: "currency", currency: "EUR" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { style: "currency", currency: "JPY", currencyDisplay: "code", currencySign: "accounting" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { style: "currency", currency: "BHD", maximumFractionDigits: 1 }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { style: "unit", unit: "kilometer-per-hour", unitDisplay: "long" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { notation: "compact" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { notation: "compact", compactDisplay: "long" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { minimumSignificantDigits: 2 }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { minimumFractionDigits: 1, maximumFractionDigits: 4 }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { roundingPriority: "morePrecision", maximumFractionDigits: 2, maximumSignificantDigits: 3 }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { useGrouping: false }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { useGrouping: true }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { roundingIncrement: 5, minimumFractionDigits: 2, maximumFractionDigits: 2, roundingMode: "floor" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("th-TH-u-nu-thai").resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("th-TH-u-nu-thai", { numberingSystem: "arab" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.NumberFormat("en-US", { numberingSystem: "bogus" }).resolvedOptions()));

// The plural rules, which resolve the same digit options and report them by a
// rule of their own: never both pairs, where a number format reports both
// under a written priority. `pluralCategories` is CLDR's order rather than
// alphabetical.
console.log(JSON.stringify(new Intl.PluralRules("en-US").resolvedOptions()));
console.log(JSON.stringify(new Intl.PluralRules("ar").resolvedOptions()));
console.log(JSON.stringify(new Intl.PluralRules("ru", { type: "ordinal" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.PluralRules("cy", { minimumFractionDigits: 1 }).resolvedOptions()));
console.log(JSON.stringify(new Intl.PluralRules("en", { roundingPriority: "morePrecision", maximumFractionDigits: 2, maximumSignificantDigits: 3 }).resolvedOptions()));

// The date-time format, whose field values are the pattern's rather than the
// call's: `{ minute: "2-digit" }` resolves to `numeric` in `en-US`, and
// `{ hour: "2-digit", minute: "numeric" }` resolves to a 2-digit minute,
// because what the generator answered is what the format writes.
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("th-TH", { timeZone: "UTC" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", dateStyle: "full" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", dateStyle: "long", timeStyle: "medium" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", minute: "2-digit" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", hour: "2-digit", minute: "numeric" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("de-DE", { timeZone: "UTC", hour: "numeric", minute: "2-digit" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("ja-JP", { timeZone: "UTC", hour: "numeric", hour12: true }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", hourCycle: "h11", hour: "numeric" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US-u-hc-h23", { timeZone: "UTC", hour: "numeric" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US-u-hc-h23", { timeZone: "UTC", hour: "numeric", hour12: true }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", weekday: "long", era: "short", year: "numeric", month: "long", day: "numeric" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", second: "numeric", fractionalSecondDigits: 2 }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", timeZoneName: "longGeneric", hour: "numeric" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "asia/calcutta" }).resolvedOptions()));
console.log(JSON.stringify(new Intl.DateTimeFormat("en-US", { timeZone: "UTC", numberingSystem: "arab" }).resolvedOptions()));

// The receiver may be a `const` bound to the construction, which is the same
// pair a pattern is found through: the answer was decided where the options
// were written, so the member reaches back to that node.
const money = new Intl.NumberFormat("fr-FR", { style: "currency", currency: "CHF" });
console.log("bound ", JSON.stringify(money.resolvedOptions()));
const when = new Intl.DateTimeFormat("fr-FR", { timeZone: "Europe/Zurich", dateStyle: "short" });
console.log("bound ", JSON.stringify(when.resolvedOptions()));

// It is an ordinary object, so what a program does with it is what it does
// with any other.
const opts = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).resolvedOptions();
console.log(opts.style, opts.currency, opts.maximumFractionDigits, opts.locale);
console.log(Object.keys(opts).length);
console.log(new Intl.Segmenter("en", { granularity: "sentence" }).resolvedOptions());

// A written `false` is not the absence of an option. `da` puts uppercase first
// without being asked and a `kn` or `kf` keyword on the tag sets the attribute
// too, so a call that says otherwise has to turn it off rather than leave it
// where ICU had it. It changes what `compare` answers and not only what is
// reported, which is why both are printed. The receiver is a `const` bound to
// the construction, a formatter arriving as a parameter having no options to
// report.
const knTag = new Intl.Collator("de-u-kn-true");
console.log("kn tag ", knTag.resolvedOptions().numeric, knTag.compare("a10", "a9"));
const knOff = new Intl.Collator("de-u-kn-true", { numeric: false });
console.log("kn off ", knOff.resolvedOptions().numeric, knOff.compare("a10", "a9"));
const knOn = new Intl.Collator("de-u-kn-false", { numeric: true });
console.log("kn on  ", knOn.resolvedOptions().numeric, knOn.compare("a10", "a9"));
const kfDa = new Intl.Collator("da-DK");
console.log("kf da  ", kfDa.resolvedOptions().caseFirst, kfDa.compare("a", "A"));
const kfOff = new Intl.Collator("da-DK", { caseFirst: "false" });
console.log("kf off ", kfOff.resolvedOptions().caseFirst, kfOff.compare("a", "A"));
const kfUp = new Intl.Collator("da-DK", { caseFirst: "upper" });
console.log("kf up  ", kfUp.resolvedOptions().caseFirst, kfUp.compare("a", "A"));
const kfLow = new Intl.Collator("da-DK", { caseFirst: "lower" });
console.log("kf low ", kfLow.resolvedOptions().caseFirst, kfLow.compare("a", "A"));
const kfTag = new Intl.Collator("de-u-kf-lower");
console.log("kf tag ", kfTag.resolvedOptions().caseFirst, kfTag.compare("a", "A"));
const kfBoth = new Intl.Collator("de-u-kf-lower", { caseFirst: "false" });
console.log("kf both", kfBoth.resolvedOptions().caseFirst, kfBoth.compare("a", "A"));
const kfUpTag = new Intl.Collator("da-u-kf-upper", { caseFirst: "false" });
console.log("kf up t", kfUpTag.resolvedOptions().caseFirst, kfUpTag.compare("a", "A"));
