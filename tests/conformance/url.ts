// `URL` and `URLSearchParams`, which WinterTC requires and which a handler
// cannot route without: `req.url` is a target rather than a URL, and parsing
// it is every program's first line.
//
// The parser under this is `ada`, which is the one node ships. That is the
// whole argument for it and it is not speed: every line below is a place the
// standard is more particular than it looks, and matching node on all of them
// by construction beats matching it one case at a time. `runtime/vendor/NOTICE`
// has the measurement, and it is not the fastest of the three.

// -------------------------------------------------------------- the parts

const u = new URL("https://user:pw@Example.COM:8443/a/./b/../c?x=1&y=2#frag");
console.log(u.href);
console.log(u.protocol, u.username, u.password);
console.log(u.host, u.hostname, u.port);
console.log(u.pathname, u.search, u.hash);
console.log(u.origin);
console.log(u.toString() === u.href, u.toJSON() === u.href);

// The host lower-cases, the dot segments collapse, and neither is something a
// program asked for: parsing a URL is normalising it.
console.log(new URL("HTTP://A.B/x/../y").href);

// A relative reference against a base, which is what a link on a page is.
console.log(new URL("../d?q#h", "https://h.example/a/b/c").href);
console.log(new URL("//other.example/p", "https://h.example/a").href);
console.log(new URL("?only=query", "https://h.example/a/b").href);

// ------------------------------------------------------- what will not parse

try {
  new URL("not a url");
  console.log("bad: accepted");
} catch (e) {
  console.log("bad:", (e as Error).message);
}

// The two ways to ask without a `try`. `parse` answers `null` rather than
// throwing, which is what makes it worth having over `canParse` plus a second
// parse.
console.log(URL.canParse("https://a.b/"), URL.canParse("nope"));
const maybe = URL.parse("https://a.b/x");
console.log(maybe === null ? "null" : maybe.pathname, URL.parse("nope") === null);
console.log(URL.canParse("/rel", "https://base.example/dir/"));

// ------------------------------------------------------- the particular bits

// A default port is not part of the URL, and one that is not the default is.
console.log(new URL("http://a.b:80/").port === "", new URL("http://a.b:81/").port);
// A path is always at least a slash for a special scheme, and never invented
// for one that is not.
console.log(new URL("http://a.b").pathname, new URL("mailto:a@b.c").pathname);
// An origin is a string, and a scheme that has none says so as the four
// characters "null" rather than as a missing value.
console.log(new URL("mailto:a@b.c").origin, new URL("https://a.b:8443/").origin);
// Hosts are their own grammar: a dotted quad, an IPv6 literal in brackets, and
// a number in a radix nobody writes on purpose.
console.log(new URL("HTTPS://1.2.3.4/").hostname);
console.log(new URL("http://[::1]:99/").hostname, new URL("http://[::1]:99/").port);
console.log(new URL("http://0x7f.1/").hostname);
// What is escaped in a path and what is left alone is a table per component,
// and neither engine invents one.
console.log(new URL("http://a.b/%7Ex%20y").pathname);
console.log(new URL("http://a.b/p?a=b c#d e").href);
console.log(new URL("file:///tmp/x").protocol, new URL("file:///tmp/x").host === "");

// ------------------------------------------------------------- writing to it

// Every component is settable and a value the standard says cannot go there is
// ignored rather than refused, which is what both engines do.
const w = new URL("https://a.b/p?x=1#h");
w.pathname = "/q/r";
w.search = "?y=2";
w.hash = "top";
w.port = "8080";
console.log(w.href);
w.username = "me";
w.password = "pw";
w.host = "e.f:99";
console.log(w.href);
w.protocol = "nope";
console.log("a protocol that is not one is ignored:", w.protocol);
w.href = "https://z.z/";
console.log(w.href, w.pathname, w.port === "", w.search === "");

// --------------------------------------------------------------- the query

const q = new URL("https://a.b/p?x=1&y=2&x=3");
const sp = q.searchParams;
console.log(sp.size, sp.get("x"), sp.get("z"), sp.getAll("x").join("|"));
console.log(sp.has("y"), sp.has("z"), sp.has("x", "3"), sp.has("x", "9"));

// One object per URL, and what a program does to it reaches the URL it came
// from. Both halves of that are observable and this is what checks them.
console.log("the same object:", q.searchParams === sp);
sp.append("z", "9");
console.log(q.href);
sp.set("x", "7");
console.log(q.href, q.search);
sp.delete("y");
sp.sort();
console.log(q.href, sp.toString());

// And the other way: writing the query replaces what the params hold.
q.search = "?fresh=1";
console.log(q.searchParams.get("fresh"), q.searchParams.get("x") === null);

// A query on its own, which is where the encoding shows: a space is a plus on
// the way out and either on the way in, and everything else is percents.
const free = new URLSearchParams("a=1&b=two+words&c=%C3%A9");
console.log(free.get("b"), free.get("c"), free.toString());
console.log(new URLSearchParams("?lead=1").get("lead"), new URLSearchParams().size);
const enc = new URLSearchParams();
enc.set("a b", "c&d=e");
console.log(enc.toString());

// Order is insertion order and a name may repeat, which is why `getAll` exists
// and why iterating is not the same as reading the names.
free.append("a", "2");
console.log(free.getAll("a").join(","), free.size);
const pairs: string[] = [];
for (const [k, v] of free) pairs.push(k + "=" + v);
console.log(pairs.join(";"));
const names: string[] = [];
for (const k of free.keys()) names.push(k);
const vals: string[] = [];
for (const v of free.values()) vals.push(v);
console.log(names.join(","), vals.join(","));
const seen: string[] = [];
free.forEach((v: string, k: string) => {
  seen.push(k + ":" + v);
});
console.log(seen.join(";"));
const ent: string[] = [];
for (const [k, v] of free.entries()) ent.push(k + "->" + v);
console.log(ent.join(";"));
// The two-argument form removes only the pairs that match both.
free.delete("a", "1");
console.log(free.toString());

// ------------------------------------------------------------------ routing

// What this is all for. A target is a path and a query, and both come out of
// one parse against a base the server knows.
function route(target: string): string {
  const at = new URL(target, "http://localhost");
  const page = at.searchParams.get("page");
  return at.pathname + " page=" + (page === null ? "1" : page);
}
console.log(route("/items?page=3"));
console.log(route("/items"));
console.log(route("/a/../b?page=2&page=4"));

// `node:url`'s two file helpers, which are string work rather than a protocol
// and are how an ESM program finds a file beside itself.
//
// The three refusals are node's own and each is a different mistake: a scheme
// that is not `file:`, a host this platform has nowhere to put, and an encoded
// `/` that would make one path component into two.
import { fileURLToPath, pathToFileURL } from "node:url";

console.log(JSON.stringify(fileURLToPath("file:///a/b/c.txt")));
console.log(JSON.stringify(fileURLToPath("file:///a/b%20c.txt")));
console.log(JSON.stringify(fileURLToPath("file://localhost/a/b")));
console.log(JSON.stringify(fileURLToPath("file:///a/%C3%A9")));
console.log(JSON.stringify(fileURLToPath(new URL("file:///x/y"))));
console.log(JSON.stringify(fileURLToPath("file:///")));

for (const bad of ["http://a/b", "file://host/a", "file:///a%2Fb"]) {
  try {
    fileURLToPath(bad);
  } catch (e) {
    // The host's message names the platform it runs on, which is
    // `process.platform` wherever that is, so the word itself is not pinned.
    console.log((e as Error).message.replace(` on ${process.platform}`, " on <platform>"));
  }
}

// The inverse, which escapes the six characters a pathname would otherwise
// read as structure and leaves the rest to the parser.
console.log(String(pathToFileURL("/a/b c.txt")));
console.log(String(pathToFileURL("/a/#b?c")));
console.log(String(pathToFileURL("/a/%25")));
console.log(String(pathToFileURL("/")));
console.log(pathToFileURL("/a/b").pathname, pathToFileURL("/a/b").protocol);

// And the round trip, which is the only thing a program actually asks of them.
console.log(JSON.stringify(fileURLToPath(pathToFileURL("/a/b c.txt"))));

export {};
