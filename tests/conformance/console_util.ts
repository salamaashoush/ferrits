// engine-lacks: wasi the errno numbering `util.getSystemErrorMap` walks, which is wasi-libc's own and not Linux's
// bun-diverges: bun has its own `util.inspect` and its own console formatting,
// so the object and array lines differ throughout, and its `console.dir` of a
// string is unquoted. `tests/conformance/inspect.ts` records the same
// divergence for the formatter these are built on.
//
// The rest of `console`, and the part of `node:util` it is written in terms of.
//
// node's `console.log` is `util.format` over `util.inspect`, and the same is
// true here: one walk, reached two ways, so the three cannot disagree about how
// a value comes out. What is checked below is each rule that would otherwise
// drift silently.

import util from "node:util";

// The format specifiers, which are read at compile time when the string is a
// literal. `%%` is an escape, `%c` consumes its argument and writes nothing,
// and a placeholder nobody has an argument for stays as it was written.
console.log("%s and %d", "str", 42);
console.log("%s", "only");
console.log("no args %s");
console.log("%d%%", 50);
console.log("a %s b %s c", "x", "y");
console.log("%i and %f", 3.7, 3.7);
console.log("%j", { a: 1, b: [2, 3] });
console.log("%o", { a: 1 });
console.log("%c styled", "color: red");
console.log("%s", 42);
console.log("%s", true);
console.log("%s", { a: 1 });
console.log("%s extra", "a", "b", 3);
console.log("100%");
console.log("%z", 1);

// `group` indents everything after it, on both streams, and the label of a
// group is not itself indented by it.
console.group("g1");
console.log("inside");
console.group();
console.log("deeper");
console.error("err deeper");
console.groupEnd();
console.log("back");
console.groupEnd();
console.log("out");

// `count` keys by label and `countReset` forgets one.
console.count();
console.count();
console.count("x");
console.count();
console.count("x");
console.countReset("x");
console.count("x");

// `debug` is `log` under another name.
console.debug("dbg");
console.info("inf");

// A true assertion prints nothing. A false one is prefixed, and whether the
// prefix ends in a colon depends on whether what follows is a string.
console.assert(true, "not shown");
console.assert(false, "shown", 1, 2);
console.assert(false, 7);

// `dir` prints one value and never reads a format string, so a bare string
// comes back quoted where `log` would hand it through.
console.dir({ a: 1 });
console.dir("str");
console.dir("%s");

// `util.format` is the same walk answering a string instead of printing one.
console.log(util.format("%s and %d", "str", 42));
console.log(util.format("a", "b", 1));
console.log(util.format("%j", { a: 1 }));
console.log(util.format("%s", { a: 1 }));

// `util.inspect` writes a value as it appears inside a container, which is
// where it differs from `format("%s", x)`.
console.log(util.inspect({ a: 1, b: "x" }));
console.log(util.inspect("plain"));
console.log(util.inspect([1, 2, 3]));

// The escape sequences a terminal reads and a file should not keep.
const esc = String.fromCharCode(27);
console.log(JSON.stringify(util.stripVTControlCharacters(esc + "[31mred" + esc + "[39m")));
console.log(JSON.stringify(util.stripVTControlCharacters("a" + esc + "[1mb")));
console.log(JSON.stringify(util.stripVTControlCharacters("nothing to strip")));

// `styleText` writes the codes only to a terminal, so through a pipe this is
// the text unchanged. That is node's own check and not a simplification.
console.log(JSON.stringify(util.styleText("red", "hi")));

// `console.table`, whose columns come from the type of the rows rather than
// from walking them: an array of objects has that object's fields, anything
// else has one `Values` column, and a map has `Key` and `Values`. A column is
// as wide as its widest cell measured in display columns, so a CJK ideograph
// counts two and a combining mark counts none.
console.table([{ a: 1, b: "x" }, { a: 2, b: "yy" }]);
console.table([1, 2, 3]);
console.table(["a", "bb"]);
const rows = new Map<string, number>();
rows.set("k", 1);
rows.set("kk", 22);
console.table(rows);
const seen = new Set<number>();
seen.add(1);
seen.add(2);
console.table(seen);
// A cell shows one level and anything inside it is the kind in brackets.
console.table([{ a: { deep: 1 } }]);
// An empty collection has no columns past the index, node deriving them from
// the rows there are.
console.table([] as number[]);
// Anything that is not a collection prints as `console.log` prints it.
console.table(42);
// Widths in display columns, not bytes and not code points.
console.table([{ name: "\u65e5\u672c\u8a9e", n: 1 }, { name: "ab", n: 22 }]);
console.table([{ e: "\u{1f30d}" }]);
console.table([{ c: "e\u0301" }]);

// `util.types` asks what a value is, and here the checker has already
// answered: every one of these folds to a constant during compilation, so
// nothing is left of the call at run time.
const d = new Date(0);
const m = new Map<string, number>();
const s = new Set<number>();
console.log(util.types.isDate(d), util.types.isMap(m), util.types.isSet(s));
console.log(util.types.isDate(m), util.types.isMap(d), util.types.isRegExp(d));
console.log(util.types.isTypedArray(new Uint8Array(2)), util.types.isUint8Array(new Uint8Array(1)));
console.log(util.types.isPromise(Promise.resolve(1)), util.types.isMapIterator(m.keys()));
console.log(util.types.isSharedArrayBuffer(d), util.types.isWeakMap(m));

// The libuv error list, which is the same table `fs` throws from and which
// `util` answers rather than raises. Node numbers an entry by the negative of
// its `errno`, and the fourteen the resolver invents carry libuv's own number.
console.log(util.getSystemErrorName(-2), util.getSystemErrorName(-1), util.getSystemErrorName(-13));
console.log(util.getSystemErrorMessage(-2), "|", util.getSystemErrorMessage(-1));
console.log(util.getSystemErrorName(-3008), util.getSystemErrorMessage(-4095));
// An unknown negative answers rather than refusing, and anything else is a
// RangeError in node's words.
console.log(util.getSystemErrorName(-999));
try {
  util.getSystemErrorName(0);
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
const errors = util.getSystemErrorMap();
console.log(errors.size, errors.get(-2)!.join(","), errors.get(-3000)!.join(","));
console.log(Array.isArray(errors.get(-1)), errors.get(-999));

// `console.dirxml` is `log` under a fifth name. The inspector protocol is what
// it means in a browser, node has none to attach to, and node's own answer is
// to forward.
console.dirxml({ a: 1 }, [1, 2], "s");
console.dirxml();
