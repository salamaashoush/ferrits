function tup<const T extends readonly string[]>(xs: T): T { return xs; }
const t = tup(["a", "b"]);
console.log(t[0]);
