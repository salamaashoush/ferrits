function assertNum(v: unknown): asserts v is number {
  if (typeof v !== "number") throw new Error("no");
}
function f(v: unknown): number { assertNum(v); return v + 1; }
console.log(f(1));
