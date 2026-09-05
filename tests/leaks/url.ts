// A URL parsed and dropped every turn, and the query that points back at it.
//
//   ./target/release/tsllvm build --stats examples/leaks/url.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. This is the one
// case in the set where the shape of the mistake is a cycle rather than a
// missed release: a `URL` and its `URLSearchParams` point at each other, and
// counting both directions would leak every URL a program ever touched
// without a single count going wrong.
//
// `live=` is also the one check here that does not cover everything this file
// allocates. It counts this runtime's own allocator, and the parser under a
// URL is C++ using `malloc` and `new`, which that allocator never sees. What
// covers those is the system leak checker, run by hand rather than in the
// gate and proved on a program that leaks on purpose first:
//
//   leaks -atExit -- /tmp/t 100
//   leaks -atExit -- /tmp/t 400
//
// Both answer zero, which is the half `--stats` cannot answer.
//
// The direction that is counted is the params holding the URL, because
// mutating the params rewrites the URL's query and it may not do that through
// a dangling pointer. The URL's pointer back is borrowed and the params clears
// it on the way out, which is what makes `u.searchParams === u.searchParams`
// true without either end keeping the other alive forever.
//
// Six shapes, and each is a place a reference can go missing:
//
//   a URL parsed and dropped, which is the parser's own allocation.
//   its components read out, each of which is a string copied out of storage
//     the next mutation would invalidate.
//   a component written, which reparses and can strand what was there.
//   the query taken off it, which is the counted link, and taken twice, which
//     is the cached one.
//   the query mutated, which writes back through that link.
//   the query walked, which is two arrays and a tuple per pair.

const TURNS = Number(process.argv[2] ?? "500");

let chars = 0;
let pairs = 0;
let names = 0;

for (let turn = 0; turn < TURNS; turn++) {
  const u = new URL("https://user:pw@example.com:8443/a/./b/../c?x=1&y=2#frag");
  // Every component is a copy out of the parser's storage.
  chars += u.href.length + u.protocol.length + u.username.length
    + u.password.length + u.host.length + u.hostname.length + u.port.length
    + u.pathname.length + u.search.length + u.hash.length + u.origin.length;

  // Writing reparses, which is where what was there before has to go.
  u.pathname = "/replaced";
  u.hash = "second";
  chars += u.href.length;

  // The counted link, taken twice so the cache is exercised as well as the
  // first build of it.
  const sp = u.searchParams;
  const again = u.searchParams;
  pairs += sp.size + again.size;

  // Mutating writes back through the link, and reading the URL afterwards is
  // what proves the write landed rather than the params drifting.
  sp.append("z", "9");
  sp.set("x", "7");
  sp.delete("y");
  sp.sort();
  chars += u.search.length + sp.toString().length;
  names += sp.getAll("x").length;

  // Walking is two arrays and a tuple per pair, none of which anything else
  // here builds.
  for (const [k, v] of sp) names += k.length + v.length;
  for (const k of sp.keys()) names += k.length;
  for (const v of sp.values()) names += v.length;

  // A query with no URL behind it, which is the same object with the link
  // absent: the branch that has nothing to write back to.
  const free = new URLSearchParams("a=1&b=two+words&c=%C3%A9");
  free.append("a", "2");
  pairs += free.size;
  chars += free.toString().length;

  // A parse that answers null rather than throwing, so the failing branch is
  // walked as often as the succeeding one.
  const bad = URL.parse("not a url");
  if (bad !== null) chars += bad.href.length;
  const good = URL.parse("https://a.b/x");
  if (good !== null) chars += good.pathname.length;
}

console.log(chars, pairs, names);

export {};
