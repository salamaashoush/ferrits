// bun-diverges: bun does not implement node's `util.inspect`; it has a
// formatter of its own that breaks lines at different widths and writes a
// trailing comma. `{ a: 1 }` is three lines there. node is the reference the
// contract names, and this file is the port of node's rules, so bun differs on
// almost every line of it rather than on one edge case.
//
// What `console.log` prints a composite value as, which is node's
// `util.inspect` and not a formatting of our own.
//
// The rules are not obvious and they are not ours: `breakLength: 80`,
// `compact: 3`, `depth: 2` and `maxArrayLength: 100`, with the line-breaking
// decided by `reduceToSingleString` and the column layout by
// `groupArrayElements`, both in node's `lib/internal/util/inspect.js`. Every
// line here is one of those rules, because each is somewhere the output would
// silently differ if the port drifted.

// The short forms, on one line.
console.log([1, 2, 3]);
console.log([] as number[]);
console.log([1]);
console.log({ a: 1 });
console.log({ a: 1, b: "x" });
console.log([[1, 2], [3]]);
console.log([{ a: 1 }, { a: 2 }]);

// A string is written raw on its own and quoted inside a container, which is
// the one place the two disagree.
console.log("plain");
console.log(["plain"]);

// The quote is chosen to avoid escaping: single normally, double when the text
// has a single quote and no double.
console.log(["nested 'quote'", 'has "dq"']);
console.log(["both ' and \""]);

// Six entries stay on a line and seven become columns, right-aligned because
// they are numbers.
console.log([1, 2, 3, 4, 5, 6]);
console.log([1, 2, 3, 4, 5, 6, 7]);

const a12: number[] = [];
for (let i = 0; i < 12; i++) a12.push(i);
console.log(a12);

const a30: number[] = [];
for (let i = 0; i < 30; i++) a30.push(i);
console.log(a30);

// Past `maxArrayLength` the rest is a count rather than the elements.
const a120: number[] = [];
for (let i = 0; i < 120; i++) a120.push(i);
console.log(a120);

// A key that is not an identifier is quoted; one that is, is not.
console.log({ "needs quote": 1, valid_id: 2 });

// Wider than the break length, so one entry a line.
console.log({ long: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" });
console.log({ a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9, j: 10, k: 11, l: 12 });

// The numbers `console.log` writes differently from `String(n)`: a negative
// zero keeps its sign here and loses it there.
console.log([-0, NaN, Infinity, -Infinity, 1e21, 0.1]);
console.log(-0, String(-0));

// `depth: 2` counts from the value, so three levels show and the fourth is the
// kind in brackets.
console.log({ a: { b: { c: 1 } } });
console.log({ a: { b: { c: { d: 1 } } } });
console.log([[[1]]]);
console.log([[[[1]]]]);

// Null and undefined inside a container, which take the branch a nullable
// field takes and print the word rather than the value.
const holes: (number | null)[] = [1, null, 3];
console.log(holes);
const maybe: { a: number | undefined } = { a: undefined };
console.log(maybe);

// A tuple is an array to the formatter, whatever its elements are.
const pair: [string, number] = ["k", 2];
console.log(pair);
console.log([pair, pair]);

// Nesting that mixes the two, where the inner break decides the outer one.
console.log({ list: [1, 2, 3], name: "x" });
console.log({ rows: [{ a: 1 }, { a: 2 }] });

// A `Map` and a `Set`, which nothing could print at all: the size a map
// answers is a double and the length an array answers is an `i64`, and the
// formatter told the coercion the wrong one of the two. What that emitted was
// `sitofp i64` in front of a double, which the assembler refuses, so every
// program that logged one failed to build rather than printing wrongly.
const m = new Map([["k", 1]]);
console.log(m);
console.log(new Set([1, 2, 3]));
console.log(new Map<string, number>());
console.log(new Set<string>());
const many = new Map<number, string>();
for (let i = 0; i < 4; i++) many.set(i, "v" + i);
console.log(many);

// A `Date` prints as its ISO form, bare rather than quoted, and an invalid one
// as two words. `toISOString` throws for that value because the specification
// says so; inspecting a value is not converting one.
console.log(new Date(0));
console.log(new Date(NaN));
console.log([new Date(0), new Date(NaN)]);
console.log({ at: new Date(86400000) });
console.log(new Map<string, Date>([["k", new Date(0)]]));
