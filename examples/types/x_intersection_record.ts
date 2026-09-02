// tsllvm-refuses: joins object types
//
// The other half of `x_intersection_top.ts`. A layout that does hold fields is
// a struct with a slot per name, and a record is a map; a value that is both
// has no representation here, so the merge is refused rather than answered
// with whichever half was written first.

interface Named {
  n: number;
}

type Bad = Named & Record<string, string>;

declare const x: Bad;
console.log(typeof x);
