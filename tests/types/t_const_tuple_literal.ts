// Under a `const` type parameter a literal whose elements are of different
// types is the tuple of them, which is what `tsc` reads for every array
// literal there: `Schema.Union([ConnectionError, AuthenticationError])`
// hands a `const Members` a list of two constructors. A list of one type
// stays the array it always was.
const keep = <const M extends ReadonlyArray<{ readonly Type: unknown }>>(members: M): M => members
const two = keep([{ Type: 1 }, { Type: "x" }])
const first: number = two[0].Type
const second: "x" = two[1].Type
const same = keep([{ Type: 1 }, { Type: 2 }])
const count: number = same.length
const names = <const N extends ReadonlyArray<string>>(items: N): N => items
const tagged = names(["a", "b"])
console.log(first + 1, second, count, two.length, tagged.length, tagged[0])
