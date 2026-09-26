// node's columns are the rows' properties in the order the rows first name
// them, and rows of one layout made in two orders name them two ways, rows
// with an optional property may leave it out, and one written after the row
// was made comes after the rest: which comes first is known only as the table
// is walked, so each cell reaches the table under its property's name.
interface Row { a: number; b: number }
const one: Row = { a: 1, b: 2 };
const two: Row = { b: 3, a: 4 };
console.table([two, one]);

interface Sparse { a: number; b?: string; c?: boolean }
const rows: Sparse[] = [{ a: 1 }, { a: 2, c: true }, { b: "x", a: 3 }];
console.table(rows);
const late: Sparse = { a: 9 };
late.c = false;
late.b = "y";
console.table([late, { a: 1, b: "z" }]);
console.table([{ a: 1 }] as Sparse[]);
