// tsc-diverges: TS2869 -- `"" ?? "x"` is the whole point of the line: `??`
// falls back on null and undefined, never on a falsy value. tsc reports the
// right operand as unreachable, which is true and is what is being pinned.
let a: string | null = null;
console.log(a ?? "fallback");
a = "set";
console.log(a ?? "fallback");
let n: number | undefined = undefined;
console.log(n ?? 42, (n ?? 42) + 1);
console.log("" ?? "x", 0 ?? 7, false ?? true);
const t = `a${1 + 1}b${"c"}`;
console.log(t, `${true}`, `multi
line`);
console.log("tab\tnl\\n quote\" done");
let i = 0;
do { i = i + 1; } while (i < 3);
console.log("do-while:", i);
