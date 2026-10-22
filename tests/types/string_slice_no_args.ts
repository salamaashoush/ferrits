// `slice()` with nothing passed starts at zero and runs to the end, a copy of
// the whole string.
const owner = "salama";
console.log(owner.slice(), owner.slice().length, owner.slice(undefined, 3));
