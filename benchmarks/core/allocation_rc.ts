function kernel(n: number): number {
  let sum = 0;
  let values: { value: number }[] = [];
  for (let i = 0; i < n; i++) {
    values.push({ value: (i & 1023) + 0.25 });
    if (values.length === 64) {
      for (const value of values) sum += value.value;
      values = [];
    }
  }
  for (const value of values) sum += value.value;
  return sum;
}
let warm = 0;
for (let round = 0; round < 3; round++) warm += kernel(200000);
const start = performance.now();
const checksum = kernel(1000000);
console.log("allocation_rc:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);
