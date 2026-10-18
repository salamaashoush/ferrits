// A `let` a closure assigns lives in a cell, and a branch on it reads the
// cell's contents: where that test is the cell's last read, the cell is
// released on each way out of the branch.
function work(n: number): number {
  let failed = false;
  const f = (): void => { failed = true; };
  if (n < 0) f();
  return failed ? 0 : n;
}
function pick(n: number): string {
  let state = 0;
  const bump = (): void => { state++; };
  for (let i = 0; i < n; i++) bump();
  switch (state) {
    case 0: return "none";
    case 1: return "one";
    default: return "many";
  }
}
let total = 0;
for (let i = -3; i < 1000; i++) total += work(i);
console.log(total, pick(0), pick(1), pick(5));
