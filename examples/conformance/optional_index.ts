// A number that arrived as `number | undefined` and was narrowed is still held
// as a double, and the constant beside it in the bounds check is not.
//
// `xs[at]` after `at !== undefined` therefore emitted `fcmp oge double %at, 0`,
// which is not a comparison LLVM will assemble: the module failed to link and
// the program was never built. One side being a double makes the whole
// operation one, and every operand in it has to be.
const idx: number[] = [2, 0, 1];
const vals: string[] = ["alpha", "beta", "gamma"];

const first = idx[0];
if (first !== undefined) console.log(vals[first]);

const table = new Map<string, number>();
table.set("k", 1);
table.set("j", 2);
const at = table.get("k");
if (at !== undefined) console.log(vals[at], at >= 0, at < vals.length);

// The same shape through every comparison, so a fix that only covered one of
// them is a line that fails here rather than a program that does not link.
const n = idx[1];
if (n !== undefined) {
  console.log(n < 1, n <= 0, n > -1, n >= 0, n === 0, n !== 1);
  console.log(n + 1, n - 1, n * 2, n / 2, n % 2);
}

// And an optional read out of a table in a loop, which is where it usually
// comes from. Reading `idx[i]` under `i < idx.length` is narrowed to a
// `number` already, so the table is what keeps the option.
let total = 0;
for (const key of ["k", "missing", "j"]) {
  const v = table.get(key);
  if (v === undefined) continue;
  total += vals[v]!.length;
}
console.log(total);
