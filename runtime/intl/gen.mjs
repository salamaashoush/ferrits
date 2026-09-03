// The locale data `Intl` formats from, written out as C.
//
//   node runtime/intl/gen.mjs        # writes runtime/intl/data.h
//
// **The source is node itself**, and that is the point rather than a shortcut.
// The contract says the observable result is node's; every value here is read
// back out of `Intl.NumberFormat.prototype.formatToParts`, so what this
// compiler formats with is what node formats with, by construction. Reading
// CLDR instead would put a second implementation of ICU's own resolution
// between the data and the answer, which is where every engine that has tried
// it has drifted. `NEXT-ICU.md` carries what that drift measures at: ICU4X 2.3
// and node's ICU 78.3 agree on decimals and part company on 38 locales of 119
// for dates.
//
// It runs by hand, like `just ledger`, and what it writes is committed. A
// build reads the header and never node.
//
// The whole table is 81 distinct records over 862 locales, which is why there
// is no slicing here and no `--icu` flag for numbers: every program that
// formats one carries the world, and it costs about 25 KB that the linker
// drops entirely from a program that does not.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const OUT = path.join(HERE, "data.h");
const CLDR = path.join(HERE, "..", "vendor", "cldr");

// The parts that are the number itself. Everything before the first and after
// the last is the pattern's prefix and suffix, which is how CLDR writes a
// percent sign, an Arabic letter mark, or the space Finnish puts before one.
const NUMERIC = new Set([
  "integer", "group", "decimal", "fraction",
  "exponentSeparator", "exponentInteger", "exponentMinusSign",
  "nan", "infinity",
]);

const SCRIPTS = [
  "Latn", "Cyrl", "Arab", "Hans", "Hant", "Deva", "Guru", "Beng", "Ethi", "Grek",
  "Hebr", "Thai", "Tibt", "Mymr", "Khmr", "Laoo", "Sinh", "Taml", "Telu", "Knda",
  "Mlym", "Orya", "Gujr", "Armn", "Geor", "Jpan", "Kore", "Adlm", "Tfng", "Olck",
  "Cans", "Cher", "Nkoo", "Java", "Mong", "Syrc", "Vaii", "Yiii", "Bugi", "Bali",
];

function alphabet() {
  return "abcdefghijklmnopqrstuvwxyz".split("");
}

/// Every language subtag this node has any data for, two letters and three.
function languages() {
  const out = [];
  const A = alphabet();
  for (const a of A) {
    for (const b of A) {
      if (Intl.NumberFormat.supportedLocalesOf([a + b]).length) out.push(a + b);
    }
  }
  for (const a of A) {
    for (const b of A) {
      for (const c of A) {
        if (Intl.NumberFormat.supportedLocalesOf([a + b + c]).length) out.push(a + b + c);
      }
    }
  }
  return out;
}

/// The tags node actually holds data under, which is the set a lookup walks.
///
/// Found by asking rather than by listing: `resolvedOptions().locale` answers
/// the tag ICU settled on, so the image of that map over a wide enough set of
/// candidates is the set itself. The candidates are every language crossed
/// with every two-letter region and the scripts CLDR uses.
function available() {
  const seen = new Set();
  // Two letters and three digits, because both are regions: `es-419` is Latin
  // America and writes numbers the way English does, and a candidate set of
  // letters alone had never heard of it.
  const regions = [];
  for (const a of alphabet()) for (const b of alphabet()) regions.push((a + b).toUpperCase());
  for (let n = 0; n < 1000; n++) regions.push(String(n).padStart(3, "0"));
  const add = (tag) => {
    try {
      seen.add(new Intl.NumberFormat(tag).resolvedOptions().locale);
    } catch {
      // A tag node refuses is not one it has data under.
    }
  };
  for (const l of languages()) {
    add(l);
    for (const r of regions) add(`${l}-${r}`);
    for (const s of SCRIPTS) add(`${l}-${s}`);
  }
  return [...seen].sort();
}

function affixes(parts) {
  let a = 0;
  let b = parts.length - 1;
  while (a < parts.length && !NUMERIC.has(parts[a].type)) a++;
  while (b >= 0 && !NUMERIC.has(parts[b].type)) b--;
  return [
    parts.slice(0, a).map((p) => p.value).join(""),
    parts.slice(b + 1).map((p) => p.value).join(""),
  ];
}

const pick = (parts, type, or = "") => (parts.find((p) => p.type === type) ?? { value: or }).value;

/// What one locale's numbers are made of.
///
/// The three affix pairs are the specification's three subpatterns: what wraps
/// a positive number, a negative one, and a positive one the caller asked to
/// see a sign on. Turkish writes `%26` and Finnish `26 %`, and both are this.
function numbersOf(tag) {
  const plain = new Intl.NumberFormat(tag);
  const signed = new Intl.NumberFormat(tag, { signDisplay: "always" });
  const percent = new Intl.NumberFormat(tag, { style: "percent" });
  const percentSigned = new Intl.NumberFormat(tag, { style: "percent", signDisplay: "always" });
  const scientific = new Intl.NumberFormat(tag, { notation: "scientific" }).formatToParts(-1.5e-7);
  const sample = plain.formatToParts(-1234567.5);

  // The grouping sizes, read off where the separators fall rather than
  // declared: Hindi groups the top by two and the rest by three, and no option
  // says so. Per style, because a percent pattern carries its own: `bn-IN`
  // writes 12,34,567 as a number and 123,456,789% as a percent.
  const sizesOf = (style) => {
    const parts = new Intl.NumberFormat(tag, { style, useGrouping: "always" })
      .formatToParts(style === "percent" ? 12345678.9 : 1234567890);
    const out = [];
    let run = 0;
    for (const part of parts.slice().reverse()) {
      if (part.type === "group") {
        out.push(run);
        run = 0;
      } else if (part.type === "integer") {
        run += [...part.value].length;
      }
    }
    out.push(run);
    return out;
  };
  // How many digits past the lowest group there have to be before one is
  // written when nobody asked, which is CLDR's `minimumGroupingDigits`. Two
  // for Polish and Bulgarian, which write 1000 rather than 1 000, one for
  // English, and *three* for Ewe, which writes 12345.679 and groups nothing
  // until six digits. Found by asking at each width rather than by testing
  // one, which is what read `ee` as English.
  const sizes = sizesOf("decimal");
  const pctSizes = sizesOf("percent");
  const minGroupOf = (style, primary) => {
    if (primary === 0) return 1;
    const f = new Intl.NumberFormat(tag, { style, useGrouping: "auto" });
    for (let width = primary; width <= primary + 8; width++) {
      const value = Number(`1e${width - 1 - (style === "percent" ? 2 : 0)}`);
      if (f.formatToParts(value).some((p) => p.type === "group")) return width - primary;
    }
    // A locale that never groups at all, whatever the width.
    return 99;
  };

  const bare = new Intl.NumberFormat(tag, { useGrouping: false });
  return {
    tag,
    decimal: pick(sample, "decimal"),
    group: pick(sample, "group"),
    minus: pick(sample, "minusSign"),
    plus: pick(signed.formatToParts(1), "plusSign"),
    exponent: pick(scientific, "exponentSeparator"),
    // Everything between the separator and the exponent's digits, which is the
    // minus and whatever CLDR wraps it in: `ar` writes a left-to-right mark in
    // front of it and `ks` writes one either side, both only where the
    // exponent is negative.
    expMinus: (() => {
      const sep = scientific.findIndex((p) => p.type === "exponentSeparator");
      const at = scientific.findIndex((p) => p.type === "exponentInteger");
      return scientific.slice(sep + 1, at).map((p) => p.value).join("");
    })(),
    nan: pick(plain.formatToParts(NaN), "nan"),
    infinity: pick(plain.formatToParts(Infinity), "infinity"),
    // Zero first, so the string is indexed by the digit's own value.
    digits: bare.format(0) + bare.format(123456789),
    numbering: plain.resolvedOptions().numberingSystem,
    primary: [sizes[0], pctSizes[0]],
    secondary: [sizes[1] ?? sizes[0], pctSizes[1] ?? pctSizes[0]],
    minGroup: [minGroupOf("decimal", sizes[0]), minGroupOf("percent", pctSizes[0])],
    plainPositive: affixes(plain.formatToParts(1)),
    plainNegative: affixes(plain.formatToParts(-1)),
    plainSigned: affixes(signed.formatToParts(1)),
    percentPositive: affixes(percent.formatToParts(1)),
    percentNegative: affixes(percent.formatToParts(-1)),
    percentSigned: affixes(percentSigned.formatToParts(1)),
  };
}

// ------------------------------------------------------------ plural rules

/// CLDR's plural rule syntax, compiled.
///
/// A rule is an OR of ANDs of relations, and a relation is an operand, an
/// optional modulus, and a list of values and ranges it may equal. The whole
/// grammar is four productions and this is all four:
///
///   condition     = and_condition ('or' and_condition)*
///   and_condition = relation ('and' relation)*
///   relation      = expr ('!'? '=') range_list
///   expr          = operand ('%' value)?
///
/// The `@integer` and `@decimal` samples after the rule are for documentation
/// and are cut here. Everything before them is the rule.
const OPERANDS = ["n", "i", "v", "w", "f", "t", "c", "e"];

function parseRule(text) {
  const rule = text.split("@")[0].trim();
  if (rule === "") return null;
  return rule.split(/\bor\b/).map((group) => group.split(/\band\b/).map(parseRelation));
}

function parseRelation(text) {
  const negated = text.includes("!=");
  const [left, right] = text.split(negated ? "!=" : "=");
  const [operand, modulus] = left.trim().split("%").map((x) => x.trim());
  const at = OPERANDS.indexOf(operand);
  if (at < 0) throw new Error(`unknown plural operand ${operand} in ${text}`);
  const ranges = right.trim().split(",").map((piece) => {
    const bounds = piece.trim().split("..");
    return bounds.length === 2
      ? [Number(bounds[0]), Number(bounds[1])]
      : [Number(bounds[0]), Number(bounds[0])];
  });
  return { operand: at, negated, modulus: modulus === undefined ? 0 : Number(modulus), ranges };
}

/// The five categories a rule may name, in the order they are tried. `other`
/// has no rule of its own and is what a value matching none of them is.
const CATEGORIES = ["zero", "one", "two", "few", "many"];

function rulesOf(entry) {
  return CATEGORIES.map((c) => {
    const text = entry[`pluralRule-count-${c}`];
    return text === undefined ? null : parseRule(text);
  });
}

/// A marker no locale's list pattern contains, so splitting a formatted list
/// on it leaves exactly the literal text CLDR wraps the items in.
const MARK = "\u0001";

/// The two patterns CLDR holds per list: the pair, and the one a longer list
/// uses, whose pieces are what goes before the first item, between the first
/// and the second, between the middle ones, before the last, and after it.
///
/// Read off a formatted list of markers rather than declared, which is the
/// same trick `formatToParts` is for numbers: what comes back is node's
/// pattern and not a second reading of CLDR's.
function listPatterns(tag, type, style) {
  const f = new Intl.ListFormat(tag, { type, style });
  const two = f.format([MARK, MARK]).split(MARK);
  const many = f.format([MARK, MARK, MARK, MARK]).split(MARK);
  return [two[0], two[1], two[2], many[0], many[1], many[2], many[3], many[4]];
}

/// One locale's lists: three types and three lengths of each.
function listsOf(tag) {
  const out = [];
  for (const type of ["conjunction", "disjunction", "unit"]) {
    for (const style of ["long", "short", "narrow"]) {
      out.push(listPatterns(tag, type, style));
    }
  }
  return out;
}

/// The subtags whose canonical form is another subtag, which is what
/// `Intl.getCanonicalLocales` applies and what a lookup has to apply first:
/// `de-DD` is `de-DE` and finds German, and `de-DD` alone finds the root.
function aliases() {
  const language = [];
  const region = [];
  const canonical = (tag) => {
    try {
      return Intl.getCanonicalLocales(tag)[0];
    } catch {
      return tag;
    }
  };
  for (const l of languages()) {
    const c = canonical(l);
    if (c !== l) language.push([l, c]);
  }
  const A = alphabet();
  for (const a of A) {
    for (const b of A) {
      const r = (a + b).toUpperCase();
      const c = canonical(`en-${r}`);
      if (c !== `en-${r}`) region.push([r, c.slice(3)]);
    }
  }
  for (let n = 0; n < 1000; n++) {
    const r = String(n).padStart(3, "0");
    const c = canonical(`en-${r}`);
    if (c !== `en-${r}`) region.push([r, c.slice(3)]);
  }
  language.sort((x, y) => (x[0] < y[0] ? -1 : 1));
  region.sort((x, y) => (x[0] < y[0] ? -1 : 1));
  return { language, region };
}

/// CLDR's plural rules, compiled to the four flat tables the runtime walks.
///
/// The per-locale index is node's own resolution rather than a second one:
/// each tag is asked what `Intl.PluralRules` settles on, and the CLDR entry is
/// found by dropping subtags off that. What that leaves is the rule text both
/// engines read, so agreeing with node is then a measurement.
function compilePlurals(tags) {
  const read = (name) => JSON.parse(fs.readFileSync(path.join(CLDR, name), "utf8")).supplemental;
  const cardinal = read("plurals.json")["plurals-type-cardinal"];
  const ordinal = read("ordinals.json")["plurals-type-ordinal"];

  const ranges = [];
  const relations = [];
  const groups = [];
  const sets = [];
  const setByKey = new Map();

  const addSet = (entry) => {
    const rule = rulesOf(entry);
    // Keyed on the rule rather than on what compiling it produced: the spans
    // are fresh indices every time, so keying on those deduplicates nothing
    // and 224 languages came out as 1,196 sets.
    const text = JSON.stringify(rule);
    if (setByKey.has(text)) return setByKey.get(text);
    const spans = rule.map((one) => {
      if (one === null) return [0, 0];
      const first = groups.length;
      for (const group of one) {
        const at = relations.length;
        for (const r of group) {
          const from = ranges.length;
          for (const [lo, hi] of r.ranges) ranges.push([lo, hi]);
          relations.push([r.operand, r.negated ? 1 : 0, r.modulus, from, r.ranges.length]);
        }
        groups.push([at, relations.length - at]);
      }
      return [first, groups.length - first];
    });
    setByKey.set(text, sets.length);
    sets.push(spans);
    return sets.length - 1;
  };
  // Set zero is the one every locale falls back to: no rule and no category
  // but `other`, which is what a language CLDR has nothing for answers.
  addSet({});

  const indexOf = (table, kind) => {
    const out = [];
    const has = [];
    for (const tag of tags) {
      let resolved;
      try {
        resolved = new Intl.PluralRules(tag, { type: kind }).resolvedOptions().locale;
      } catch {
        resolved = tag;
      }
      let key = resolved;
      while (key !== "" && table[key] === undefined) {
        const cut = key.lastIndexOf("-");
        key = cut < 0 ? "" : key.slice(0, cut);
      }
      out.push(key === "" ? 0 : addSet(table[key]));
      has.push(Intl.PluralRules.supportedLocalesOf([tag]).length ? 1 : 0);
    }
    return { out, has };
  };
  const card = indexOf(cardinal, "cardinal");
  const ord = indexOf(ordinal, "ordinal");

  const lines = [];
  const w = (line = "") => lines.push(line);
  w("/// CLDR's plural rules, flattened. A rule is a run of AND-groups, each a");
  w("/// run of relations, each an operand, a modulus and the values it may");
  w("/// equal. `runtime/vendor/cldr/` is where the text came from and");
  w("/// `runtime/vendor/NOTICE` is why it is the one part read from CLDR.");
  w("typedef struct {");
  w("  int32_t lo;");
  w("  int32_t hi;");
  w("} TsiPluralRange;");
  w();
  w("typedef struct {");
  w("  /// Which of `n i v w f t c e` the relation is about.");
  w("  uint8_t operand;");
  w("  uint8_t negated;");
  w("  uint32_t modulus;");
  w("  uint16_t first;");
  w("  uint16_t count;");
  w("} TsiPluralRelation;");
  w();
  w("typedef struct {");
  w("  uint16_t first;");
  w("  uint16_t count;");
  w("} TsiSpan;");
  w();
  w(`#define TSI_PLURAL_RANGE_COUNT ${ranges.length}`);
  w(`#define TSI_PLURAL_RELATION_COUNT ${relations.length}`);
  w(`#define TSI_PLURAL_GROUP_COUNT ${groups.length}`);
  w(`#define TSI_PLURAL_SET_COUNT ${sets.length}`);
  w();
  w("static const TsiPluralRange TSI_PLURAL_RANGE[TSI_PLURAL_RANGE_COUNT] = {");
  for (let i = 0; i < ranges.length; i += 8) {
    w("  " + ranges.slice(i, i + 8).map(([lo, hi]) => `{${lo}, ${hi}}`).join(", ") + ",");
  }
  w("};");
  w();
  w("static const TsiPluralRelation TSI_PLURAL_RELATION[TSI_PLURAL_RELATION_COUNT] = {");
  for (const r of relations) w(`  {${r.join(", ")}},`);
  w("};");
  w();
  w("static const TsiSpan TSI_PLURAL_GROUP[TSI_PLURAL_GROUP_COUNT] = {");
  for (let i = 0; i < groups.length; i += 8) {
    w("  " + groups.slice(i, i + 8).map(([a, b]) => `{${a}, ${b}}`).join(", ") + ",");
  }
  w("};");
  w();
  w("/// Per rule set, the five categories in the order they are tried: zero,");
  w("/// one, two, few, many. A value matching none of them is `other`.");
  w("static const TsiSpan TSI_PLURAL_SET[TSI_PLURAL_SET_COUNT][5] = {");
  for (const spans of sets) {
    w("  {" + spans.map(([a, b]) => `{${a}, ${b}}`).join(", ") + "},");
  }
  w("};");
  w();
  for (const [name, table] of [["CARDINAL", card], ["ORDINAL", ord]]) {
    w(`static const uint16_t TSI_LOCALE_${name}[TSI_LOCALE_COUNT] = {`);
    for (let i = 0; i < table.out.length; i += 24) {
      w("  " + table.out.slice(i, i + 24).join(", ") + ",");
    }
    w("};");
    w();
  }
  w("static const uint8_t TSI_LOCALE_HAS_PLURAL[TSI_LOCALE_COUNT] = {");
  for (let i = 0; i < card.has.length; i += 32) {
    w("  " + card.has.slice(i, i + 32).join(", ") + ",");
  }
  w("};");
  return { lines, sets: sets.length };
}

/// A C string literal: escaped by code unit, so the file stays ASCII and a
/// separator nobody can see is still visible in a diff.
function cstr(s) {
  let out = '"';
  for (const b of Buffer.from(s, "utf8")) {
    if (b === 0x22 || b === 0x5c) out += "\\" + String.fromCharCode(b);
    else if (b >= 0x20 && b < 0x7f) out += String.fromCharCode(b);
    else out += "\\" + b.toString(8).padStart(3, "0");
  }
  return out + '"';
}

function main() {
  const tags = available();
  const records = tags.map(numbersOf);
  // One record per distinct set of values, and an index per tag pointing at
  // it. 862 locales share 81 records, most of the world writing numbers the
  // same way as somebody else.
  const unique = [];
  const byKey = new Map();
  const index = [];
  for (const r of records) {
    const key = JSON.stringify({ ...r, tag: "" });
    if (!byKey.has(key)) {
      byKey.set(key, unique.length);
      unique.push(r);
    }
    index.push(byKey.get(key));
  }
  const alias = aliases();
  const plurals = compilePlurals(tags);
  // `ListFormat` resolves a tag its own way, so each of the tags above is
  // asked what *it* answers and the record is that locale's. A tag with no
  // list data of its own therefore lands on whatever node lands on.
  // Deduplicated twice: once per pattern, because a locale that borrows
  // English's conjunction may write its own disjunction, and once per set of
  // nine, because most locales borrow all of them. 869 locales come out as 162
  // sets over about 300 patterns rather than 11,664 pointers.
  const patternUnique = [];
  const patternByKey = new Map();
  const patternAt = (one) => {
    const key = JSON.stringify(one);
    if (!patternByKey.has(key)) {
      patternByKey.set(key, patternUnique.length);
      patternUnique.push(one);
    }
    return patternByKey.get(key);
  };
  const listUnique = [];
  const listByKey = new Map();
  const listIndex = [];
  // Whether a tag has list data *of its own*, which is a different question
  // from what formatting it answers: `agq` has none and falls back, and
  // `supportedLocalesOf` says so. 198 of the 869 differ from the number half.
  const listHas = [];
  for (const tag of tags) {
    const set = listsOf(tag).map(patternAt);
    const key = set.join(",");
    if (!listByKey.has(key)) {
      listByKey.set(key, listUnique.length);
      listUnique.push(set);
    }
    listIndex.push(listByKey.get(key));
    listHas.push(Intl.ListFormat.supportedLocalesOf([tag]).length ? 1 : 0);
  }

  const out = [];
  const w = (line = "") => out.push(line);
  w("// @generated by runtime/intl/gen.mjs. Do not edit.");
  w("//");
  w(`// Read out of node ${process.version} through \`formatToParts\`, which is what`);
  w("// makes it node's answer rather than a second reading of CLDR. Regenerate");
  w("// with `just intl` after a node upgrade; a diff here is a locale whose");
  w("// data changed between two ICU releases, and it is the only warning there");
  w("// is that a program's output moved.");
  w("//");
  w(`// ICU ${process.versions.icu}, CLDR ${process.versions.cldr}, Unicode ${process.versions.unicode}.`);
  w();
  w("#ifndef TSI_INTL_DATA_H");
  w("#define TSI_INTL_DATA_H");
  w();
  w("#include <stdint.h>");
  w();
  w("/// What wraps a number: the prefix and suffix of one of CLDR's three");
  w("/// subpatterns.");
  w("typedef struct {");
  w("  const char *prefix;");
  w("  const char *suffix;");
  w("} TsiAffix;");
  w();
  w("/// One locale's numbers. `plain` and `percent` hold the positive, the");
  w("/// negative and the signed-positive subpattern, in that order.");
  w("typedef struct {");
  w("  const char *decimal;");
  w("  const char *group;");
  w("  const char *minus;");
  w("  const char *plus;");
  w("  const char *exponent;");
  w("  const char *exponent_minus;");
  w("  const char *nan;");
  w("  const char *infinity;");
  w("  const char *digits;");
  w("  const char *numbering;");
  w("  TsiAffix plain[3];");
  w("  TsiAffix percent[3];");
  w("  /// Per style, decimal then percent: a percent pattern carries its own");
  w("  /// grouping, and `bn-IN` is where the two differ.");
  w("  uint8_t primary[2];");
  w("  uint8_t secondary[2];");
  w("  uint8_t min_group[2];");
  w("} TsiNumbers;");
  w();
  w(`#define TSI_NUMBERS_COUNT ${unique.length}`);
  w(`#define TSI_LOCALE_COUNT ${tags.length}`);
  w();
  w("static const TsiNumbers TSI_NUMBERS[TSI_NUMBERS_COUNT] = {");
  for (const r of unique) {
    const affix = (a) => `{${cstr(a[0])}, ${cstr(a[1])}}`;
    w(`  { ${cstr(r.decimal)}, ${cstr(r.group)}, ${cstr(r.minus)}, ${cstr(r.plus)},`);
    w(`    ${cstr(r.exponent)}, ${cstr(r.expMinus)}, ${cstr(r.nan)}, ${cstr(r.infinity)},`);
    w(`    ${cstr(r.digits)}, ${cstr(r.numbering)},`);
    w(`    {${affix(r.plainPositive)}, ${affix(r.plainNegative)}, ${affix(r.plainSigned)}},`);
    w(`    {${affix(r.percentPositive)}, ${affix(r.percentNegative)}, ${affix(r.percentSigned)}},`);
    w(`    {${r.primary.join(", ")}}, {${r.secondary.join(", ")}}, {${r.minGroup.join(", ")}} },`);
  }
  w("};");
  w();
  w("/// Every tag node holds data under, sorted, and which record each names.");
  w("static const char *const TSI_LOCALE_TAG[TSI_LOCALE_COUNT] = {");
  for (let i = 0; i < tags.length; i += 6) {
    w("  " + tags.slice(i, i + 6).map(cstr).join(", ") + ",");
  }
  w("};");
  w();
  w("static const uint8_t TSI_LOCALE_NUMBERS[TSI_LOCALE_COUNT] = {");
  for (let i = 0; i < index.length; i += 24) {
    w("  " + index.slice(i, i + 24).join(", ") + ",");
  }
  w("};");
  w();
  w("/// The subtags whose canonical form is a different subtag, sorted by the");
  w("/// one written. Both halves are what `Intl.getCanonicalLocales` applies.");
  w("typedef struct {");
  w("  const char *from;");
  w("  const char *to;");
  w("} TsiAlias;");
  w();
  w(`#define TSI_LANGUAGE_ALIAS_COUNT ${alias.language.length}`);
  w(`#define TSI_REGION_ALIAS_COUNT ${alias.region.length}`);
  w();
  w("static const TsiAlias TSI_LANGUAGE_ALIAS[TSI_LANGUAGE_ALIAS_COUNT] = {");
  for (const [from, to] of alias.language) w(`  {${cstr(from)}, ${cstr(to)}},`);
  w("};");
  w();
  w("static const TsiAlias TSI_REGION_ALIAS[TSI_REGION_ALIAS_COUNT] = {");
  for (const [from, to] of alias.region) w(`  {${cstr(from)}, ${cstr(to)}},`);
  w("};");
  w();
  w("/// One list pattern: the pair's three pieces, then the five a longer list");
  w("/// is made of, which are what goes in front, after the first item, between");
  w("/// the middle ones, before the last, and after it.");
  w("typedef struct {");
  w("  const char *piece[8];");
  w("} TsiListPattern;");
  w();
  w(`#define TSI_LIST_PATTERN_COUNT ${patternUnique.length}`);
  w(`#define TSI_LIST_COUNT ${listUnique.length}`);
  w();
  w("static const TsiListPattern TSI_LIST_PATTERN[TSI_LIST_PATTERN_COUNT] = {");
  for (const one of patternUnique) w(`  {{${one.map(cstr).join(", ")}}},`);
  w("};");
  w();
  w("/// One locale's lists, as which pattern each of the nine is. Three types,");
  w("/// conjunction then disjunction then unit, and three lengths of each.");
  w("static const uint16_t TSI_LISTS[TSI_LIST_COUNT][9] = {");
  for (const set of listUnique) w(`  {${set.join(", ")}},`);
  w("};");
  w();
  w("static const uint8_t TSI_LOCALE_LIST[TSI_LOCALE_COUNT] = {");
  for (let i = 0; i < listIndex.length; i += 24) {
    w("  " + listIndex.slice(i, i + 24).join(", ") + ",");
  }
  w("};");
  w();
  w("/// Whether a tag has list data of its own, which is what");
  w("/// `Intl.ListFormat.supportedLocalesOf` answers and is not the same");
  w("/// question as what formatting it produces.");
  w("static const uint8_t TSI_LOCALE_HAS_LIST[TSI_LOCALE_COUNT] = {");
  for (let i = 0; i < listHas.length; i += 32) {
    w("  " + listHas.slice(i, i + 32).join(", ") + ",");
  }
  w("};");
  w();
  for (const line of plurals.lines) w(line);
  w();
  w("#endif");
  w();

  fs.writeFileSync(OUT, out.join("\n"));
  const bytes = fs.statSync(OUT).size;
  console.log(
    `wrote ${path.relative(process.cwd(), OUT)}: ${tags.length} locales, `
      + `${unique.length} number records, ${listUnique.length} list records, `
      + `${plurals.sets} plural rule sets, `
      + `${alias.language.length + alias.region.length} aliases, `
      + `${bytes} bytes`,
  );
}

main();
