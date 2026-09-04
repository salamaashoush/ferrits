// `Intl.NumberFormat` in a *type* position, which is the global's own name and
// not a module anything imported. TypeScript declares these as interfaces
// inside an `Intl` namespace, so a program that hands one of them to a
// function writes the same dotted name it constructed it with.
//
// Seven of the nine resolve. `Intl.Segmenter` and `Segments` do not and are
// refused by name: both carry the granularity in the type, a word segment
// having an `isWordLike` the other two do not, so neither name stands for one
// type. `x_intl_segmenter_type.ts` is that refusal.

const fmt = (f: Intl.NumberFormat, v: number): string => f.format(v);
const cmp = (c: Intl.Collator, a: string, b: string): number => c.compare(a, b);
const when = (d: Intl.DateTimeFormat, t: Date): string => d.format(t);
const one = (p: Intl.PluralRules, v: number): string => p.select(v);
const list = (l: Intl.ListFormat, xs: string[]): string => l.format(xs);
const ago = (r: Intl.RelativeTimeFormat, n: number): string => r.format(n, "day");
const named = (n: Intl.DisplayNames, code: string): string | undefined => n.of(code);

console.log(fmt(new Intl.NumberFormat("de-DE"), 1234.5));
console.log(cmp(new Intl.Collator("de-DE"), "a", "b"));
console.log(when(new Intl.DateTimeFormat("de-DE", { dateStyle: "short", timeZone: "UTC" }), new Date(0)));
console.log(one(new Intl.PluralRules("de-DE"), 1));
console.log(list(new Intl.ListFormat("de-DE"), ["a", "b"]));
console.log(ago(new Intl.RelativeTimeFormat("de-DE"), -1));
console.log(named(new Intl.DisplayNames("de-DE", { type: "region" }), "US"));

// The same name as the type of a binding rather than of a parameter, which is
// where a formatter built once and used in a loop lands.
const money: Intl.NumberFormat = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
});
for (const v of [1, 1000, 1234.5]) {
  console.log(money.format(v));
}
