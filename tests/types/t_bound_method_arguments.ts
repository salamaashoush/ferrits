class Formatter {
  format(value: number = 42, suffix: string = "!"): string { return String(value) + suffix; }
}
const formatter = new Formatter();
const bound = formatter.format.bind(formatter);
console.log(bound(), bound(0), bound(7, "?"));

class Counter {
  base: number;
  constructor(base: number) { this.base = base; }
  total(...values: number[]): number { let out = this.base; for (const value of values) out += value; return out; }
}
class DoubleCounter extends Counter {
  total(...values: number[]): number { return super.total(...values) * 2; }
}
const original: Counter = new DoubleCounter(10);
const other = new Counter(20);
const total = original.total.bind(other);
const values = [1, 2, 3];
console.log(total(), total(...values));
const pair: [number, string] = [8, "?"];
console.log(bound(...pair));
