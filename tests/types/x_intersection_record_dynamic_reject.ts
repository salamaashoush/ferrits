// ferrits-refuses: has no property `other`
//
// The half of `x_intersection_record.ts` that is not representable. The join
// answers the layout, so a key only the index signature named is not one this
// value has: `tsc` types `x.other` as `string` and here it is refused by name.
interface Named {
  n: number;
}
type Both = Named & Record<string, string>;
declare const x: Both;
console.log(x.other);
