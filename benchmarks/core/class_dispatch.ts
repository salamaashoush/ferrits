class Base {
  value: number;
  constructor(value: number) { this.value = value; }
  read(): number { return this.value; }
}
class Derived extends Base {
  read(): number { return this.value + 0.5; }
}
const values: Base[] = [new Base(1.25), new Derived(2.5)];
function kernel(n: number): number {
  let sum = 0;
  for (let i = 0; i < n; i++) sum += values[i & 1].read();
  return sum;
}
let warm = 0;
for (let round = 0; round < 30; round++) warm += kernel(10000000);
const start = performance.now();
const checksum = kernel(50000000);
console.log("class_dispatch:" + (performance.now() - start));
console.log("checksum:" + checksum + ":" + warm);
