// Patterns built while the program runs, which the interpreter in
// `runtime/regexp.c` matches rather than a matcher compiled ahead of time.
const source = (s: string) => (process.argv.length > 99 ? "" : s);

function show(label: string, re: RegExp, input: string) {
  const m = re.exec(input);
  console.log(label, re.test(input), m ? [...m] : null, m?.index, re.lastIndex);
}

show("literal", new RegExp(source("salama")), "hello salama ashoush");
show("class", new RegExp(source("[a-c]+\\d")), "zzabca9");
show("negated", new RegExp(source("[^a-z]+")), "abcDEF12ghi");
show("anchored", new RegExp(source("^/user/(\\w+)$")), "/user/salama");
show("anchor miss", new RegExp(source("^/user/(\\w+)$")), "/users/salama/x");
show("alternation", new RegExp(source("^(?:GET|POST|PUT)$")), "POST");
show("lazy", new RegExp(source("<(.+?)>")), "<a><b>");
show("greedy", new RegExp(source("<(.+)>")), "<a><b>");
show("counted", new RegExp(source("^\\d{2,4}-x{0,1}$")), "2026-x");
show("optional group", new RegExp(source("^(a)?b$")), "b");
show("backref", new RegExp(source("(\\w)\\1")), "abccd");
show("lookahead", new RegExp(source("\\d+(?=px)")), "width: 40px");
show("negative lookahead", new RegExp(source("\\b(?!un)\\w+")), "undo redo");
show("lookbehind", new RegExp(source("(?<=\\$)\\d+")), "cost $25");
show("ignore case", new RegExp(source("SALAMA"), "i"), "Salama");
show("dot all", new RegExp(source("a.b"), "s"), "a\nb");
show("no dot all", new RegExp(source("a.b")), "a\nb");
show("multiline", new RegExp(source("^b$"), "m"), "a\nb\nc");
show("unicode", new RegExp(source("^.$"), "u"), "\u{1F600}");
show("empty", new RegExp(source("")), "abc");

const named = new RegExp(source("(?<year>\\d{4})-(?<month>\\d{2})"));
const nm = named.exec("on 2026-10 and 2027-01");
console.log(nm?.groups?.year, nm?.groups?.month, nm?.index);

const global = new RegExp(source("a(\\d)"), "g");
let step: RegExpExecArray | null;
while ((step = global.exec("a1 b2 a3 a4")) !== null) {
  console.log("global", step[0], step[1], step.index, global.lastIndex);
}
console.log("global after", global.lastIndex);

const sticky = new RegExp(source("\\d"), "y");
console.log(sticky.test("12a"), sticky.lastIndex, sticky.test("12a"), sticky.lastIndex, sticky.test("12a"), sticky.lastIndex);

console.log("salama ashoush".replace(new RegExp(source("(\\w+) (\\w+)")), "$2 $1"));
console.log("a1b22c333".replace(new RegExp(source("\\d+"), "g"), (d) => `<${d.length}>`));
console.log("a-b_c d".split(new RegExp(source("[-_ ]"))));
console.log("x1y2z3".match(new RegExp(source("\\d"), "g")));
console.log([..."k1=v1;k2=v2".matchAll(new RegExp(source("(\\w+)=(\\w+)"), "g"))].map((m) => m[1] + ":" + m[2]));
console.log("  trim me  ".replace(new RegExp(source("^\\s+|\\s+$"), "g"), ""));
console.log(new RegExp(source("a/b")).source, new RegExp(source("x"), "gimsuy").flags);

// The router's shape: one alternation of anchored routes, each ending in an
// empty group whose position says which route matched.
const routes = ["/", "/user/:id", "/post/:id/comments"];
const parts = routes.map((r) => r.replace(/:\w+/g, "([^/]+)") + "$()");
const matcher = new RegExp(`^(?:${parts.map((p) => p.replace(/^\//, "\\/")).join("|")})`);
for (const path of ["/", "/user/salama", "/post/7/comments", "/nope"]) {
  const m = path.match(matcher);
  console.log(path, m ? m.indexOf("", 1) : -1, m ? m.slice(1).filter((x) => x !== undefined && x !== "") : null);
}
export {};
