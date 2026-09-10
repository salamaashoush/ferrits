type Value = { kind: "left"; left: number } | { kind: "right"; right: number };
const values: Value[] = [{ kind: "left", left: 1.25 }, { kind: "right", right: 2.5 }];
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) {
    const value = values[i & 1];
    sum += value.kind === "left" ? value.left : value.right;
  }
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(1000000);
const start = performance.now();
const checksum = kernel(5000000);
console.log("union_narrowing:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);
