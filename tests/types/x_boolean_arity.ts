// tsc-rejects: TS2554
// ferrits-refuses: takes 1..1 argument(s)
//
// `Boolean(x)` takes whatever it is given because every value here has a
// truthy half, and the table writes `_` in that position for exactly that
// reason. What `_` does not mean is that the call is unchecked: the arity is
// still the table's, and a second argument is a program `tsc` rejects too.

console.log(Boolean(1, 2));
