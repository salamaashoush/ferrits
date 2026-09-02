type Pt = [number, number?];
const a: Pt = [1];
const b: Pt = [1, 2];
console.log(a[0], a[1] ?? -1, b[1] ?? -1);
