// A generic function's instance called from another generic's instance takes
// its parameters in the representation that instance chose: a `number` that
// is not an integer arrives as the double it is.
function inner<T>(v: T, n: number): string { return String(v) + ":" + n; }
function outer<T>(v: T): string { return inner(v, NaN) + " " + inner(v, 1.5) + " " + inner(v, 3); }
console.log(outer<string>("a"));
console.log(outer<number>(2));
console.log(outer<boolean>(true));
