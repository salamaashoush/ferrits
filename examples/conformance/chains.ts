// Adapter chains, which the compiler fuses into one loop when the callbacks
// cannot observe each other. The answers have to match either way, including
// the index a callback is handed after a filter has dropped something and the
// order the callbacks run in when one of them has an effect.
const a = [1, 2, 3, 4, 5, 6, 7, 8];

console.log(a.map((x) => x * 2).filter((x) => x % 3 === 0).reduce((p, q) => p + q, 0));
console.log(a.map((x) => x * 2).map((x) => x + 1).join(","));
console.log(a.filter((x) => x > 3).map((x, i) => x * 10 + i).join(","));
console.log(a.filter((x) => x % 2 === 0).filter((x) => x > 4).join(","));

let seen = "";
a.map((x) => x + 1).forEach((x, i) => { seen = seen + String(i) + "=" + String(x) + " "; });
console.log(seen.trim());

// A callback with an effect is not fused, so every `f` still runs before any
// `g` and the log records that order.
let log = "";
const out = a
  .map((x) => { log = log + "m"; return x * 2; })
  .filter((x) => { log = log + "f"; return x > 6; });
console.log(out.join(","), log);

const words = ["alpha", "be", "gamma", "hi"];
console.log(words.filter((w) => w.length > 2).map((w) => w.toUpperCase()).join("-"));
console.log(words.map((w) => w.length).reduce((p, q) => p + q, 0));

// A fused callback is built where the call would have gone, so these are the
// shapes that build has to handle: a function expression rather than an arrow,
// a body that captures a variable from the frame around it, and a conditional.
const k = 3;
console.log(a.map(function (x) { return x * k; }).filter((x) => x > 10).join(","));
console.log(a.map((x) => (x > 4 ? x : -x)).reduce((p, q) => p + q, 0));
console.log(a.filter((x) => x !== k).map((x) => x + k).join(","));
