// Arrays inside objects: a thousand rows each holding a thousand numbers, and
// a walk over all of them. The payloads are separate allocations, so this is
// the pointer hop from the object to its array and then the array itself.
class Row {
  cells: number[];
  tag: number;
  constructor(n: number, tag: number) {
    this.cells = [];
    for (let i = 0; i < n; i++) this.cells.push(i);
    this.tag = tag;
  }
}

const ROWS = 2000;
const COLS = 1000;
const rows: Row[] = [];
for (let i = 0; i < ROWS; i++) rows.push(new Row(COLS, i));

const start = Date.now();
let s = 0;
for (let pass = 0; pass < 6; pass++) {
  for (let r = 0; r < ROWS; r++) {
    const row = rows[r]!;
    const cs = row.cells;
    for (let c = 0; c < COLS; c++) s += cs[c]!;
    s += row.tag;
  }
}
console.log("arrays_in_class:" + (Date.now() - start));
console.log("check:" + s);
