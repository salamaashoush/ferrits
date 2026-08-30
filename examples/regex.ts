// Every pattern is compiled where it is written, so what these exercise is the
// matcher the emitter produced rather than an engine reading a program.
//
// Arrays of strings are joined rather than printed: bun quotes a string in an
// array with `"` and node with `'`, so printing one compares two engines
// against each other rather than either against this compiler.

const NEGATIVE = /^-\d/;
console.log(NEGATIVE.test("-42"), NEGATIVE.test("-x"), NEGATIVE.test("42"));

// A count over one character, greedy and lazy, and the walk back that lets
// what follows it match.
console.log(/a{2,3}b/.test("aaab"), /a{2,3}b/.test("ab"), /a+?b/.test("aaab"));

// Alternation, where each branch carries what follows it.
console.log(/(ab|a)c/.test("ac"), /(ab|a)c/.test("abc"), /(ab|a)c/.test("bc"));

// Classes, negated classes, and the escapes that stand for a set.
console.log("some.name/x".replaceAll(/[^a-zA-Z0-9_]/g, "_"));
console.log("a   b\tc  d".split(/\s+/).join("|"));
console.log(/\bfoo\b/.test("a foo b"), /\bfoo\b/.test("afoob"));

// A replacement that is a function, called with the match and each group.
console.log("--config-path".replaceAll(/-([a-z])/g, (_, c: string) => c.toUpperCase()));

// `$1` and `$&` in a replacement string.
console.log("a<b>c".replace(/<(\w)>/, "[$1]"), "xyz".replace(/y/, "($&)"));

// Anchors, and what `m` does to them.
console.log("a\nb".replace(/^./gm, "-"), /x$/.test("ax"), /x$/.test("xa"));

// A subject that is not ASCII: a class of ASCII characters must not match a
// byte of a character above it, and a negated one must match the character
// rather than each of its bytes.
console.log("héllo wörld".replaceAll(/[^a-z]/g, "."));
console.log("héllo".split(/l/).join("|"), /é/.test("héllo"), /\w/.test("é"));

// Where a match begins, in the units a program counts in.
console.log("a-b".search(/-/), "abc".search(/z/), "héllo-x".search(/-/));

// Every match, which is what `g` answers.
console.log("x1y22z333".match(/\d+/g)?.join(",") ?? "none");
console.log("no digits".match(/\d+/g) === null);

// An empty match still moves on, rather than finding the same nothing forever.
console.log("abc".replace(/x*/g, "-"), "abc".split(/x*/).join("|"));
