// A method called on a union whose every member has it, a list of maps of
// different value types: each member's call, chosen by what the value is.
const a = new Map<string, number>([["x", 1], ["y", 2]]);
const b = new Map<string, string>([["x", "one"]]);
const c = new Map<string, boolean>([["x", true], ["z", false]]);
for (const memos of [a, b, c]) memos.delete("x");
console.log(a.size, b.size, c.size, [...a.keys()].join(","), [...c.keys()].join(","));
for (const memos of [a, b, c]) console.log(memos.has("z"), memos.size);
