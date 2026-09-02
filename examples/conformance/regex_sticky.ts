// bun-diverges: JavaScriptCore's inspector quotes a string inside a match
// array with `"` where node uses `'`, which is the printing and not the
// match: every other line here is identical in both.
// A sticky pattern: one position to try, and it is `lastIndex`.
//
// This is what a tokeniser is written against and why the flag is worth
// having: each pattern is attempted where the cursor is, and the one that
// matches moves it on. Without it the same loop is a `slice` of the rest of
// the subject per position, which is a copy of the line per token.
//
// `y` is not `g` with an anchor. A global pattern searches forward from
// `lastIndex` and a sticky one only tries it, so the same subject and the same
// cursor give different answers; both are below.
const word = new RegExp("[A-Za-z_][A-Za-z0-9_]*", "y");
const space = new RegExp("[ \t]+", "y");
const number = new RegExp("[0-9]+", "y");
const punct = new RegExp("[=+;(){}<>.,]", "y");
const line = "let x1 = foo(42) + y.z;";

const out: string[] = [];
let at = 0;
while (at < line.length) {
  word.lastIndex = at;
  space.lastIndex = at;
  number.lastIndex = at;
  punct.lastIndex = at;
  const s = space.exec(line);
  if (s !== null) {
    at = space.lastIndex;
    continue;
  }
  const w = word.exec(line);
  if (w !== null) {
    out.push(`word:${w[0]}`);
    at = word.lastIndex;
    continue;
  }
  const n = number.exec(line);
  if (n !== null) {
    out.push(`num:${n[0]}`);
    at = number.lastIndex;
    continue;
  }
  const p = punct.exec(line);
  if (p !== null) {
    out.push(`punct:${p[0]}`);
    at = punct.lastIndex;
    continue;
  }
  out.push(`?:${line[at]}`);
  at++;
}
console.log(out.join(" "));

// What the flag reads back as, which is where it sits in `dgimsuvy`.
const both = new RegExp("a", "gy");
console.log(word.flags, word.sticky, word.global, both.flags, both.sticky, both.global);

// The difference between the two, on one subject.
const sticky = new RegExp("b", "y");
const walking = new RegExp("b", "g");
sticky.lastIndex = 0;
walking.lastIndex = 0;
console.log("y at 0:", sticky.exec("ab"), "lastIndex now", sticky.lastIndex);
console.log("g at 0:", walking.exec("ab")?.[0], "lastIndex now", walking.lastIndex);
sticky.lastIndex = 1;
console.log("y at 1:", sticky.exec("ab")?.[0], "lastIndex now", sticky.lastIndex);

// `test` moves the cursor too, and a failure resets it.
const t = new RegExp("ab", "y");
t.lastIndex = 0;
console.log(t.test("abab"), t.lastIndex, t.test("abab"), t.lastIndex, t.test("abab"), t.lastIndex);

// And a pattern written down rather than built, which is the same matcher.
const written = new RegExp("\\d+", "y");
written.lastIndex = 3;
console.log(written.exec("abc123def"), written.lastIndex);
written.lastIndex = 0;
console.log(written.exec("abc123def"), written.lastIndex);
