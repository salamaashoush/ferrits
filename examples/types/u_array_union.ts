// `length` on a union of arrays. Every member has one and answers a `number`,
// so the read is a switch over the tag the cell already carries and one read
// per arm.
function count(v: string[] | number[]): number { return v.length; }
console.log(count(["a", "b"]), count([1, 2, 3]));
