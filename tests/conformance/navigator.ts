// Node's `navigator`: the members it has, with the values node derives them
// from. `userAgent` is this runtime's own name, as bun's and deno's are, and
// is not printed here.

console.log(navigator.language, navigator.languages.join(","));
console.log(typeof navigator.hardwareConcurrency, navigator.hardwareConcurrency > 0);
console.log(typeof navigator.userAgent);
