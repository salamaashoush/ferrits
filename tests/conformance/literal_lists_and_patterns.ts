// A list of lists written with no annotation is the union of what each
// holds, as tsc reads it, and a pattern written where only an object can go,
// an `unknown`, is the `RegExp` over the same matcher.
const rows = [[1, 2, 3], ["a", "b"], [{ x: 1 }], [1, "mixed"]];
console.log(rows, rows.length, rows.map((r) => r.length));
const nested = [[1, 2], [3.5], []];
console.log(nested);
const loose: unknown = /re+/g;
const list: unknown[] = [1, /a+/i, "s"];
const holder: { p: unknown } = { p: /z/i };
console.log(loose, String(loose), list, holder, (holder.p as RegExp).test("Z"), loose instanceof RegExp);
