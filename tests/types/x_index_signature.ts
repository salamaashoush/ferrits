type Bag = { [k: string]: number };
const b: Bag = { a: 1, b: 2 };
console.log(b["a"], Object.keys(b).length);
