// tsllvm-refuses: `console.table` over rows whose layout was made in more than one property order is not built
// node's columns are the rows' properties in the order the rows first name
// them, and rows of one layout made in two orders name them two ways: which
// comes first is known only as the table is walked.
interface Row { a: number; b: number }
const one: Row = { a: 1, b: 2 };
const two: Row = { b: 3, a: 4 };
console.table([two, one]);
