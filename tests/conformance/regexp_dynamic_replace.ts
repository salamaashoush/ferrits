// A replacement function over a pattern built at run time is handed the
// match and then `any`s, which the pattern's group count sorts into groups,
// the offset, the subject and the named groups as it runs. `source` reads as
// the pattern between two slashes, and a group that took no part is an
// `undefined` slot wherever the match goes.
const src = (s: string) => (process.argv.length > 99 ? "" : s);

console.log("a1b22c333".replace(new RegExp(src("\\d+"), "g"), (d) => `<${d.length}>`));
console.log("k1=v1;k2=v2".replace(new RegExp(src("(\\w+)=(\\w+)"), "g"), (m, k, v, off) => `${v}=${k}@${off}`));
console.log("x-y".replace(new RegExp(src("(?<a>\\w)-(?<b>\\w)")), (m, a, b, off, input, groups) => `${groups.b}${groups.a}|${input}|${off}`));
console.log("ab".replace(new RegExp(src("(z)?b")), (m, z) => `[${z}]`));
function up(s: string): string {
  return s.toUpperCase();
}
console.log("salama ashoush".replaceAll(new RegExp(src("\\b\\w"), "g"), up));

for (const s of ["a/b", "a\\/b", "[/]", "\n", "", "a\\nb", "\r ", "x[a/]/y"]) {
  const r = new RegExp(src(s));
  console.log(JSON.stringify(r.source), String(r), r.test("a/b"));
}
console.log(/a\/b/.source, String(/[/]/));

const m = new RegExp(src("^(a)?b$")).exec("b")!;
console.log(m);
const xs: string[] = m.slice();
console.log(xs, xs.length, [...m]);
console.log(m.join("-"), String(m), m.slice().join(), JSON.stringify(m));
