// A pattern built at run time that starts with `^` and a literal is tried at
// the subject's start only, the literal compared once and stepped over, and a
// subject not starting with it fails without walking forward. Sticky and
// global patterns start where `lastIndex` says, so a `^` there matches only
// at zero, and under `m` it matches after every newline instead.
const route = new RegExp("^\\/json\\/([^/]+)$()")
for (const path of ["/json/salama", "/json/ashoush/x", "/jso", "x/json/a", "/json/", "/json/a%20b"]) {
  const m = path.match(route)
  console.log(path, route.test(path), m ? [m.index, m[1], m.indexOf("", 1)] : null)
}
const sticky = new RegExp("^ab(c)", "y")
sticky.lastIndex = 2
console.log(sticky.test("ababc"), sticky.lastIndex)
sticky.lastIndex = 0
console.log(sticky.exec("abcab")?.[1], sticky.lastIndex)
const global = new RegExp("^ab", "g")
console.log("abab".match(global), global.exec("xab"), "abab".replace(global, "-"))
const lines = new RegExp("^ab(\\d)", "gm")
console.log("ab1\nab2\nxab3".match(lines), [..."ab1\nab2".matchAll(lines)].map((m) => m[1]))
const alt = new RegExp("^(?:ab|ac)d")
console.log(alt.test("acd"), alt.test("abd"), alt.test("aed"))
export {};
