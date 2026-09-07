// The other half of `x_intersection_top.ts`. A layout that does hold fields is
// a struct with a slot per name and a record is a map, so a value that is both
// has no one representation here. What the join answers is the layout, and
// that is what `tsc` answers for every name the layout holds: `both.n` is
// `string` rather than the index signature's type, the named member winning on
// both sides.
//
// What is left is a read of a key only the index signature named, which is
// refused by name in `x_intersection_record_dynamic_reject.ts`. A value
// carrying a key the layout has not got is already refused where it is
// written, so nothing here can hold one and be read for it.
//
// Effect describes every tagged struct as `Simplify<{ _tag: T } & Fields>`,
// and twenty-one of its sites were this one counting what cascaded off it.

interface Named {
  n: string;
}

type Both = Named & Record<string, string>;

const both: Both = { n: "one" };
const named: string = both.n;
console.log(named, both.n);

// Nothing but index signatures has no layout to answer, so the join is one.
type Twice = Record<string, string> & Record<string, string>;
const twice: Twice = { a: "two" };
console.log(twice["a"]);
