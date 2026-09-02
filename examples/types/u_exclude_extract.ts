type E = Exclude<"a" | "b" | "c", "c">;
type X = Extract<"a" | "b", "a">;
const e: E = "a";
const x: X = "a";
console.log(e, x);
