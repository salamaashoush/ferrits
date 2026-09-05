// A query string parsed and written back, which is what a request does.
//
//   ./target/release/tsllvm build --stats examples/leaks/querystring.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// A parse builds a table of tagged values, and the two shapes it can hold are
// released differently: a name seen once holds a string and a name seen twice
// holds an array of them, which is the one place a value already in the table
// moves rather than being replaced. Getting that wrong is a string released
// twice or one never released at all, and neither is something `--rc-check`
// can see: the count either goes wrong at the free or simply never comes back.
//
// The names differ per turn on purpose. A table keyed on constants would grow
// once and stay, and what is being measured is the tables themselves going
// away again.
const TURNS = Number(process.argv[2] ?? "500");

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  const n = String(i);
  const q =
    "name" + n + "=alpha&name" + n + "=beta&plain" + n + "=one+two" +
    "&coded" + n + "=%E2%82%AC&empty" + n + "&novalue" + n + "=";
  const parsed = querystringParse(q);
  sink += Object.keys(parsed).length;

  // Reading one of each shape out, so a value that was narrowed is released as
  // well as one nothing looked at.
  const twice = parsed["name" + n];
  if (Array.isArray(twice)) {
    sink += twice.length;
  }
  const once = parsed["plain" + n];
  if (typeof once === "string") {
    sink += once.length;
  }

  // And back out, which is the other half of what a form handler does.
  sink += querystringStringify(parsed).length;
  sink += querystringStringify({ a: n, b: [n, n], c: i, d: true }).length;

  // The escapes on their own, which allocate a string each and are the two
  // members a middleware calls most.
  sink += escapeOne("a b/c" + n).length;
  sink += unescapeOne("a%20b%2Fc" + n).length;
}
console.log("turns:", TURNS, "sink:", sink);

import querystring from "node:querystring";

function querystringParse(s: string): Record<string, unknown> {
  return querystring.parse(s);
}

function querystringStringify(o: Record<string, unknown>): string {
  return querystring.stringify(o);
}

function escapeOne(s: string): string {
  return querystring.escape(s);
}

function unescapeOne(s: string): string {
  return querystring.unescape(s);
}
export {};
