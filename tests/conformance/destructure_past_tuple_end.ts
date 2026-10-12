// An array pattern over an array literal binds each position the literal
// has and `undefined` at one past its end, which is what a default there
// replaces.
const [a, , b = 5] = [1, 2];
console.log(a, b);

const [c, d = "x"] = ["only"];
console.log(c, d);

let [p = 1, q = 2, r = 3] = [10];
p += q + r;
console.log(p);

const [[x, y = 9] = [0], z = "z"] = [[4]];
console.log(x, y, z);
