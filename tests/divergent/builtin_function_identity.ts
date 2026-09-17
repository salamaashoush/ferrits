// irreconcilable: a builtin has no body of its own here to be one function.
// A builtin taken as a value twice is two functions.
//
// `Math.floor` is lowered where it is called, from the types at that call, so
// what stands where the name is written as a value is the arrow that calls it
// and each place it is written gets its own: the one in a `string[]`'s `map`
// is the string parse and nothing wider, which one shared function could not
// be. node has one `Math.floor`, so two variables holding it are identical
// there and are not here. Comparing the names directly is refused by name
// rather than answered, which leaves this, through two bindings, as the one
// way to see it.
const first = Math.floor;
const second = Math.floor;
console.log(first === second, first === first, first(2.5) === second(2.5));
