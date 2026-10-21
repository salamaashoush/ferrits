// `match` over a pattern built at run time answers what `exec` does without
// `g` and the plain array of every match with it, which the runtime decides
// by the object's own flag.
const build = (source: string, flags: string): RegExp => new RegExp(source, flags);

const once = "salama/ashoush".match(build("(a)(s)", ""));
console.log(once, once?.index, once?.input, once?.groups);
const all = "salama/ashoush".match(build("a(s)?", "g"));
console.log(all, all?.length, all?.index, all?.input, all?.groups);
console.log("xyz".match(build("q", "g")), "xyz".match(build("q", "")));

const named = "2026-10".match(build("(?<year>\\d+)-(?<month>\\d+)", ""));
console.log(named?.groups?.year, named?.[2]);

// Hono's router: the empty group that matched says which handler it was.
const route = build("^/a$()|^/b/([^/]+)$()", "");
for (const path of ["/a", "/b/salama", "/c"]) {
  const m = path.match(route);
  if (!m) {
    console.log(path, "none");
    continue;
  }
  const params: string[] = m;
  console.log(path, m.indexOf("", 1), params.length, params[2]);
}

const g = build("a", "g");
g.lastIndex = 3;
console.log("banana".match(g), g.lastIndex);

// An array of strings, whichever way it was built.
const lit = /(\w)(\w)/.exec("salama");
if (lit) {
  console.log(lit.map((s) => s.toUpperCase()), lit.join("-"), lit.includes("a"));
  const copy = lit.slice(1);
  console.log(copy, lit.filter((s) => s.length === 1).length);
  lit.push("ashoush");
  console.log(lit.length, lit.at(-1), lit.index);
  const held: string[] | null = lit;
  console.log(held?.[3]);
}
