// `??=` on a target that cannot be absent never stores and never evaluates
// its right side; tsc accepts it, so it compiles to the read it is.

let calls = 0;
function next(): number {
  calls++;
  return 99;
}

let n = 3;
const got = (n ??= next());
let s = "kept";
s ??= String(next());
const o = { count: 1, label: "x" };
o.count ??= next();
o.label ??= "never";
const xs = [4, 5];
xs[0] ??= next();
console.log(n, got, s, o.count, o.label, xs, calls);
