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

// The searching sinks stop at the first element they answer for, so the fused
// loop leaves early rather than running to the end. What a miss answers with
// is the accumulator's starting value, and `every` is the one that stops on
// the callback saying no.
console.log(a.map((x) => x * 2).some((x) => x > 8), a.map((x) => x * 2).some((x) => x > 99));
console.log(a.map((x) => x * 2).every((x) => x > 1), a.map((x) => x * 2).every((x) => x > 4));
console.log(a.map((x) => x * 2).find((x) => x > 6), a.map((x) => x * 2).find((x) => x > 99));
console.log(a.map((x) => x * 2).findIndex((x) => x > 6), a.map((x) => x * 2).findIndex((x) => x > 99));

// The index a search is handed is its own position, so a filter ahead of it
// shifts what `findIndex` answers.
console.log(a.filter((x) => x % 2 === 0).findIndex((x, i) => i === 2));
console.log(a.filter((x) => x > 3).find((x, i) => i === 1));
console.log(words.map((w) => w + "!").find((w) => w.length > 3));
console.log(words.filter((w) => w.length > 2).every((w) => w.length > 1));

// A callback may call something that answers from its arguments and leaves
// nothing behind, which is what lets the ordinary string and Math shapes fuse.
// The receiver's type is what decides it: `padStart` on a string is pure and
// `push` on an array is not.
console.log(words.filter((w) => w.length > 2).map((w) => w.toUpperCase()).join("-"));
console.log(words.map((w) => w.slice(0, 2)).filter((w) => w.endsWith("a")).join(","));
console.log(a.map((x) => Math.abs(x - 5)).filter((x) => x > 1).reduce((p, q) => p + q, 0));
console.log(a.map((x) => Math.min(x, 4)).every((x) => x <= 4));
console.log(words.map((w) => w.length.toString()).join(""));
