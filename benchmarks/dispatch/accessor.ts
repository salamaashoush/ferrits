// A getter and a setter, which are methods the program did not write as calls.
class Cell {
  private v: number;
  constructor(v: number) { this.v = v; }
  get value(): number { return this.v; }
  set value(n: number) { this.v = n; }
}

const N = 100000000;
const cs: Cell[] = [];
for (let i = 0; i < 64; i++) cs.push(new Cell(i));
const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) { const c = cs[i & 63]!; c.value = c.value + 1; s += c.value; }
console.log("accessor:" + (Date.now() - start));
console.log("check:" + s);
