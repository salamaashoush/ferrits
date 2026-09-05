// A literal string type is a `string`, held exactly as one, so it
// concatenates like one. The test read `Ty::Str` and nothing else, so
// `"x" + "y"` fell through to the arithmetic arm and reported that `+` is not
// defined for two strings. A discriminant read off an interface is the
// ordinary way to have one.

const a: "x" = "x";
const b: "y" = "y";
type Two = "p" | "q";
const two: Two = "q";

const both: string = a + b;
const left: string = a + "z";
const right: string = "w" + b;
const set: string = two + "!";

console.log(both, left, right, set, a + b + "!");
console.log(a + 1, 1 + b, a + true);
