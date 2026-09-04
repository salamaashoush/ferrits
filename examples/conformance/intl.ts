// bun-diverges: bun reports `agq` as a locale `Intl.ListFormat` and
// `Intl.PluralRules` support and node does not, which is a difference in what
// each engine's ICU carries rather than in what either formats. node is the
// reference the contract names, so what is compared exactly is node.
//
// `Intl.NumberFormat`, `Intl.ListFormat` and `Intl.PluralRules`, which is
// where the locale data comes in.
//
// ECMA-402's own surface, reached by the name every engine gives it. What
// formats here is **ICU4C**, vendored under `runtime/vendor/icu/` at the
// version node bundles: node, bun and deno all format with this library, so
// the answer is node's by construction rather than by a second reading of
// CLDR. A program that never writes `Intl` links none of it, the archive
// being read a member at a time, and `NEXT-ICU.md` has what `--icu` slices
// for the ones that do.
//
// **The options are read where they are written.** That is the whole reason
// this is a builtin type rather than a library class: node negotiates the
// locale, resolves the options against what the data has and builds the state
// on every construction, 3.3 microseconds of it against 0.21 to format with
// the result, and all three are compile-time work here. The price is that an
// options bag has to be at the call site, which is the same rule `fs` and
// `TextDecoder` follow.
//
// **The rounding is the part worth reading.** Nine modes decide from the
// digits, and which digits is not a matter of taste: the shortest decimal that
// reads back as the double is what ICU rounds from, so `ceil` on 0.1 at two
// places is 0.1 and not the 0.11 the exact expansion would give.

const locales: string[] = ["en-US", "de-DE", "fr-FR", "hi-IN", "ar-EG", "ja-JP", "de-CH",
  "bn-IN", "fi-FI", "tr-TR", "he-IL", "eu-ES", "pl-PL", "ee", "tok", "fa-IR"];
const values: number[] = [0, 1, -1, 0.5, -0.5, 2.5, 1000, 10000, 1234.5, 1234567.891,
  -1234567890123, 0.000001, 1e21, 0.1, 99.995, 12345.6789, -0.0001, 1e-7];

// The plain form, which is the separators, the digits and the grouping. Hindi
// groups the top by two, Ewe writes nothing under six digits, `tok` groups by
// two, `ar-EG` writes Arabic-Indic digits, and Swiss German uses an apostrophe.
for (const l of locales) {
  const f = new Intl.NumberFormat(l);
  for (const v of values) {
    console.log(l, v, f.format(v));
  }
}

// A percent carries its own pattern, and its own grouping: Turkish writes the
// sign in front, Finnish behind a space, Basque in front of one, and `bn-IN`
// groups a percent by three where it groups a number by two.
for (const l of locales) {
  const f = new Intl.NumberFormat(l, { style: "percent" });
  for (const v of values) {
    console.log(l, "pct", v, f.format(v));
  }
}

// Every rounding mode, at two places and at none. Four of them look only at
// the sign of what is being dropped, four at whether it is more than half, and
// `halfEven` at the digit in front of it.
{
  const f = new Intl.NumberFormat("en-US", { roundingMode: "ceil", maximumFractionDigits: 2 });
  const g = new Intl.NumberFormat("en-US", { roundingMode: "floor", maximumFractionDigits: 2 });
  const h = new Intl.NumberFormat("en-US", { roundingMode: "expand", maximumFractionDigits: 2 });
  const i = new Intl.NumberFormat("en-US", { roundingMode: "trunc", maximumFractionDigits: 2 });
  const j = new Intl.NumberFormat("en-US", { roundingMode: "halfCeil", maximumFractionDigits: 0 });
  const k = new Intl.NumberFormat("en-US", { roundingMode: "halfFloor", maximumFractionDigits: 0 });
  const m = new Intl.NumberFormat("en-US", { roundingMode: "halfExpand", maximumFractionDigits: 0 });
  const n = new Intl.NumberFormat("en-US", { roundingMode: "halfTrunc", maximumFractionDigits: 0 });
  const o = new Intl.NumberFormat("en-US", { roundingMode: "halfEven", maximumFractionDigits: 0 });
  for (const v of values) {
    console.log("round", v, f.format(v), g.format(v), h.format(v), i.format(v));
    console.log("half", v, j.format(v), k.format(v), m.format(v), n.format(v), o.format(v));
  }
}

// The digit options: a floor and a ceiling on the fraction, a floor on the
// integer, and the other rule entirely, which counts the digits that mean
// something wherever the point falls.
{
  const f = new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 5 });
  const g = new Intl.NumberFormat("en-US", { minimumIntegerDigits: 6 });
  const h = new Intl.NumberFormat("en-US", {
    minimumSignificantDigits: 3,
    maximumSignificantDigits: 6,
  });
  const i = new Intl.NumberFormat("en-US", {
    minimumFractionDigits: 2,
    trailingZeroDisplay: "stripIfInteger",
  });
  const j = new Intl.NumberFormat("en-US", {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
    roundingIncrement: 5,
  });
  for (const v of values) {
    console.log("digits", v, f.format(v), g.format(v), h.format(v), i.format(v), j.format(v));
  }
}

// Scientific and engineering, where the exponent is the leading digit's place
// and rounding can move it: 99.995 to three places is 100, whose leading digit
// is one place further along, so the standard formats, checks and asks again.
for (const l of ["en-US", "de-DE", "ar-EG", "fa-IR", "tok"]) {
  const f = new Intl.NumberFormat(l, { notation: "scientific" });
  const g = new Intl.NumberFormat(l, { notation: "engineering" });
  for (const v of values) {
    console.log(l, "exp", v, f.format(v), g.format(v));
  }
}

// The sign, which is a subpattern rather than a character: Arabic wraps it in
// marks and `negative` hides it on a value that rounded away to zero.
for (const l of ["en-US", "ar", "fi-FI"]) {
  const f = new Intl.NumberFormat(l, { signDisplay: "always" });
  const g = new Intl.NumberFormat(l, { signDisplay: "never" });
  const h = new Intl.NumberFormat(l, { signDisplay: "exceptZero" });
  const i = new Intl.NumberFormat(l, { signDisplay: "negative" });
  for (const v of values) {
    console.log(l, "sign", v, f.format(v), g.format(v), h.format(v), i.format(v));
  }
}

// Grouping, and the three answers past "yes": `min2` asks for two digits in
// the group above the lowest and cannot ask for fewer than the locale does,
// which is why Ewe still needs three.
for (const l of ["en-US", "pl-PL", "ee", "hi-IN"]) {
  const f = new Intl.NumberFormat(l, { useGrouping: false });
  const g = new Intl.NumberFormat(l, { useGrouping: "min2" });
  const h = new Intl.NumberFormat(l, { useGrouping: "always" });
  for (const v of values) {
    console.log(l, "group", v, f.format(v), g.format(v), h.format(v));
  }
}

// A tag is settled the way ECMA-402 says: canonicalised, then the longest
// prefix the data has. `iw` is Hebrew's old code, `DD` is East Germany's, and
// `de-Latn-DE-u-nu-latn` carries a script, a region and an extension.
for (const tag of ["de", "de-DE", "DE-de", "de-Latn-DE", "de-DE-u-nu-latn", "de-DD",
  "iw", "iw-IL", "in", "zh-TW", "zh-Hant", "sr-Latn", "es-419", "de-DE-1901"]) {
  console.log("tag", tag, Intl.getCanonicalLocales(tag).join(","),
    new Intl.NumberFormat(tag).format(-1234567.5));
}
console.log("many", Intl.getCanonicalLocales(["iw", "DE-de", "ja"]).join(","));
console.log("supported", Intl.NumberFormat.supportedLocalesOf(["de-DE", "zz", "ja"]).join(","));
console.log("supported one", Intl.NumberFormat.supportedLocalesOf("fr").join(","));

// `Number.prototype.toLocaleString`, which is the same formatter with no
// object left over: node builds a whole `Intl.NumberFormat` here and throws it
// away, and this holds one on the stack. The no-argument form is the host's
// locale, so what is compared is the shape of the answer.
for (const l of ["en-US", "de-DE", "hi-IN", "ar-EG", "tok"]) {
  for (const v of values) {
    console.log(l, "toLocale", v, v.toLocaleString(l),
      v.toLocaleString(l, { style: "percent" }),
      v.toLocaleString(l, { minimumFractionDigits: 2, maximumFractionDigits: 4 }));
  }
}
console.log("host", (1234.5).toLocaleString().length >= 5);

// `Intl.ListFormat`, which is the same shape over a different table: two
// patterns per locale and kind, the pair and the longer list, because English
// writes `a and b` but `a, b, and c`. 869 locales share 162 sets over 295
// distinct patterns, and 198 of them borrow their lists while writing their own
// numbers, which is what `supportedLocalesOf` reports separately.
{
  const lists: string[][] = [[], ["a"], ["a", "b"], ["a", "b", "c"], ["a", "b", "c", "d"]];
  for (const l of ["en-US", "de-DE", "ja-JP", "ar-EG", "he-IL", "es-ES"]) {
    const and = new Intl.ListFormat(l);
    const or = new Intl.ListFormat(l, { type: "disjunction" });
    const unit = new Intl.ListFormat(l, { type: "unit", style: "narrow" });
    const short = new Intl.ListFormat(l, { style: "short" });
    for (const xs of lists) {
      console.log(l, "list", xs.length, and.format(xs), "|", or.format(xs), "|",
        unit.format(xs), "|", short.format(xs));
    }
  }
  console.log("list supported",
    Intl.ListFormat.supportedLocalesOf(["de-DE", "agq", "ja", "zz"]).join(","));
  console.log("number supported",
    Intl.NumberFormat.supportedLocalesOf(["de-DE", "agq", "ja", "zz"]).join(","));
}

// `Intl.PluralRules`, which used to be the one part of `Intl` node does not
// hand over: `select` answers the category and never the rule, so a rule read
// back from its answers is a guess about a function of six operands. That was
// worth two files of CLDR of its own until the surface became ICU4C, which
// carries the rules the same way it carries everything else.
//
// The digit options decide the answer rather than only its shape: `v` and `f`
// are read off the number as the rules would write it, so a minimum fraction
// digit moves English's 1 from `one` to `other`.
{
  const counts: number[] = [0, 1, 2, 3, 5, 11, 21, 22, 101, 111, 1000000, 1.5, 2.0, 0.5];
  for (const l of ["en", "ru", "pl", "ar", "cy", "ga", "he", "lt", "mt", "sl", "fr", "pt"]) {
    const card = new Intl.PluralRules(l);
    const ord = new Intl.PluralRules(l, { type: "ordinal" });
    const fixed = new Intl.PluralRules(l, { minimumFractionDigits: 1 });
    for (const v of counts) {
      console.log(l, "plural", v, card.select(v), ord.select(v), fixed.select(v));
    }
  }
  console.log("plural supported",
    Intl.PluralRules.supportedLocalesOf(["de-DE", "agq", "ja", "zz"]).join(","));
}

// `style: "currency"`, `style: "unit"` and `notation: "compact"`, which are
// ICU's own to know. Every option becomes one skeleton at compile time, so
// `{ style: "currency", currency: "EUR", currencySign: "accounting" }` is the
// constant string `currency/EUR sign-accounting` before the program runs.
for (const tag of ["en-US", "de-DE", "fr-FR", "ja-JP", "ar-EG", "en-IN", "hi-IN"]) {
  console.log("currency", tag,
    new Intl.NumberFormat(tag, { style: "currency", currency: "USD" }).format(1234.5),
    new Intl.NumberFormat(tag, { style: "currency", currency: "JPY" }).format(1234.5),
    new Intl.NumberFormat(tag, { style: "currency", currency: "BHD" }).format(1234.5678),
    new Intl.NumberFormat(tag, { style: "currency", currency: "DEM" }).format(1));
  // The four ways to name a currency. `name` is a plural form rather than a
  // symbol, so it is the rules and the patterns together.
  console.log("display", tag,
    new Intl.NumberFormat(tag, { style: "currency", currency: "SEK" }).format(1),
    new Intl.NumberFormat(tag, { style: "currency", currency: "SEK", currencyDisplay: "narrowSymbol" }).format(1),
    new Intl.NumberFormat(tag, { style: "currency", currency: "SEK", currencyDisplay: "code" }).format(1),
    new Intl.NumberFormat(tag, { style: "currency", currency: "USD", currencyDisplay: "name" }).format(2));
  // The accounting pattern, which writes a negative in parentheses and in 18
  // locales groups the integer differently from the standard one.
  console.log("accounting", tag,
    new Intl.NumberFormat(tag, { style: "currency", currency: "USD", currencySign: "accounting" }).format(-1234567890),
    new Intl.NumberFormat(tag, { style: "currency", currency: "USD" }).format(-1234567890));
  // Units, which are ECMA-402's sanctioned list and the `-per-` compounds of
  // two of them. Anything else is refused by name while compiling.
  console.log("unit", tag,
    new Intl.NumberFormat(tag, { style: "unit", unit: "kilometer-per-hour" }).format(50),
    new Intl.NumberFormat(tag, { style: "unit", unit: "meter", unitDisplay: "long" }).format(1),
    new Intl.NumberFormat(tag, { style: "unit", unit: "meter", unitDisplay: "long" }).format(2),
    new Intl.NumberFormat(tag, { style: "unit", unit: "byte", unitDisplay: "narrow" }).format(1024));
  // Compact, whose pattern is per magnitude *and* per plural category: `fr`
  // writes a thousand as `mille`, with no number in the pattern at all.
  console.log("compact", tag,
    new Intl.NumberFormat(tag, { notation: "compact" }).format(1234),
    new Intl.NumberFormat(tag, { notation: "compact" }).format(999999),
    new Intl.NumberFormat(tag, { notation: "compact", compactDisplay: "long" }).format(1000),
    new Intl.NumberFormat(tag, { notation: "compact", compactDisplay: "long" }).format(2000000),
    new Intl.NumberFormat(tag, { notation: "compact", style: "currency", currency: "USD" }).format(1234567));
}
// The digit options a currency does not decide, against the ones it does, and
// the two rules `roundingPriority` chooses between.
console.log("digits",
  new Intl.NumberFormat("de-DE", { style: "currency", currency: "EUR", notation: "scientific" }).format(1234.5),
  new Intl.NumberFormat("en-US", { style: "currency", currency: "BHD", maximumFractionDigits: 1 }).format(1234.5678),
  new Intl.NumberFormat("en-US", { style: "currency", currency: "JPY", minimumFractionDigits: 3 }).format(1234.567),
  new Intl.NumberFormat("en-US", { roundingPriority: "morePrecision", maximumFractionDigits: 2, maximumSignificantDigits: 3 }).format(1234),
  new Intl.NumberFormat("en-US", { roundingPriority: "lessPrecision", maximumFractionDigits: 2, maximumSignificantDigits: 3 }).format(1234),
  (1234.5).toLocaleString("en-US", { style: "currency", currency: "USD" }));

// What the standard refuses about the digit options is refused here while
// compiling rather than caught at run time, the options being written at the
// call: `examples/types/intl_digits_*.ts` pin the three by their messages.
// A tag is the other way round, because a program may build one out of a
// request header, so those are below and throw.
// A tag that is not structurally one: three letters after a region is a
// language and not a variant, so `en-GB-oed` fits nothing and every engine
// refuses it rather than reading it as `en-GB`.
for (const bad of ["not a tag at all", "en-GB-oed", "de-DE-", "12345"]) {
  try {
    console.log("canonical", bad, Intl.getCanonicalLocales(bad).join(","));
  } catch (e) {
    console.log("rejected", bad, e instanceof Error ? e.name : String(e));
  }
  // `supportedLocalesOf` asks two questions that look like one. A tag nobody
  // has data for is left out of the answer, and a tag that fits no grammar
  // stops the call: `zz` above comes back empty and these throw.
  try {
    console.log("supported", bad, Intl.NumberFormat.supportedLocalesOf([bad]).join(","));
  } catch (e) {
    console.log("rejected", bad, e instanceof Error ? e.name : String(e));
  }
}

export {};
