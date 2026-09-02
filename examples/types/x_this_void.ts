// `this: void` declares that a function takes no receiver, which is what a
// function here already is. It is a promise about the caller rather than a
// parameter, so it is read and nothing else.
function twice(this: void, a: number): number { return a * 2; }
type Cb = (this: void, n: number) => number;
const inc: Cb = (n) => n + 1;
console.log(twice(21), inc(1));
