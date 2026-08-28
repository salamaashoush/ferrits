// tsc-diverges: TS2532 -- the loop index below is proved inside the array, so
// it keeps the plain element type. That proof is the point of this file, and
// tsc --noUncheckedIndexedAccess does not have it.
// Out-of-range reads yield undefined, exactly as in JavaScript. Accesses the
// compiler can prove in range keep the plain element type, so the ordinary
// loop idiom needs no annotation.
const a = [10, 20, 30];
console.log(a[0], a[2], a[3], a[-1]);
console.log(a[3] === undefined, a[3] === null);

let sum = 0;
for (let i = 0; i < a.length; i++) { sum = sum + a[i]; }   // proven in range
console.log("sum:", sum);

const maybe = a[99];
console.log(maybe ?? -1, (maybe ?? 0) + 1);

const words = ["x", "y"];
console.log(words[5], words[5] === undefined, (words[5] ?? "none").length);
