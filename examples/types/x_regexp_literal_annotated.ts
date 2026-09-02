// tsllvm-refuses: a pattern written down is compiled where it is written and has no value to store
// `RegExp` names the object `new RegExp` builds, because that is the one of the
// two that is a value. A pattern written down is a note that the literal is in
// sight: it compiles to the matcher emitted for it, and reading one out of an
// array is already "this pattern is not one written down".
const r: RegExp = /a+/;
console.log(r.test("aaa"));
