// A `%j` in a format string writes its argument as JSON, and an argument of
// `{}` or `object` may be any shape `unknown` has, the described box among
// them. The writer for one is `unknown`'s, reached by converting the value
// first, since the two tag their members differently.

const text: string = "present %j";
const repeated: {} & unknown & {} = 8;
const listed: {} & unknown = [1, "a"];
const boxed: object = new Date(0);
console.log(text, repeated);
console.log("%j and %j", repeated, listed);
console.log(text, listed);
console.log("%j", boxed);
