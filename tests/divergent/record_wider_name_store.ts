// irreconcilable: a record of numbers under a name that takes any value still holds only numbers.
//
// `Record<string, number>` goes where `Record<string, unknown>` is declared
// as the same table, which is what node hands over and what keeps a store
// through one name visible through the other. TypeScript then lets the wider
// name store anything, and node stores it, leaving a string in what the
// narrower name still calls a record of numbers.
//
// A table here holds its values as what its type said, a number as eight
// bytes of double, so a string has nowhere to go in it. The store stops the
// program with a `TypeError` rather than leave a slot the table's own readers
// would misread. A value the table can hold is stored, as node stores it.
const counts: Record<string, number> = { a: 1 };
const wide: Record<string, unknown> = counts;
wide.b = 2;
console.log(counts.b, Object.keys(counts).join(","));
try {
  wide.c = "text";
  console.log("stored", typeof wide.c);
} catch (error) {
  console.log((error as Error).name);
}
console.log(Object.keys(counts).join(","));
