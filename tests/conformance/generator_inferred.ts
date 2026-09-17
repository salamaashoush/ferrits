function* range(a: number, b: number, step = 1) { for (let i = a; i < b; i += step) yield i; }
console.log([...range(0, 10, 3)]);
function* words() { yield "a"; yield "b"; }
for (const w of words()) console.log(w.toUpperCase());
function* mixed(flag: boolean) { if (flag) yield 1; else yield "one"; }
console.log([...mixed(true)], [...mixed(false)]);
function* pairs(xs: number[]) { for (const x of xs) yield { x, sq: x * x }; }
console.log([...pairs([2, 3])].map((p) => p.sq));
function* delegating() { yield* range(0, 2); yield* [7, 8]; }
console.log([...delegating()]);
