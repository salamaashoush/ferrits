// irreconcilable: a property an assertion claimed, read before it is written, is the zero of its type.
//
// `{} as Record<"a" | "b", number>` says both properties are there and
// writes neither. node reads `undefined` out of one until it is assigned,
// which the type says cannot happen. A number is held here as eight bytes of
// double with no value to spare for an absence its type does not admit, so
// the read answers `0`.
//
// What lists the value's properties is right either way: the layout keeps a
// mark for whether each was written, so `Object.keys`, `in` and
// `JSON.stringify` see the ones that were, in the order they were given.
const counts = {} as Record<"a" | "b", number>;
counts.b = 2;
console.log(Object.keys(counts).join(","), "a" in counts, JSON.stringify(counts));
console.log(counts.a);
