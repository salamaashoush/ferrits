// irreconcilable: no flag moves the check, it is where the claim is visible.
// The one place the check behind `x!` is not where node's is.
//
// node returns `undefined` from the read and throws off the *next* one, so an
// assertion whose value is never used as the type it claims prints `undefined`
// and lives. Here the check is at the assertion, because that is the only
// place the claim is still visible: by the next statement the value is a
// `string` and every read of one is a load with nothing in front of it.
//
// Matching node exactly would mean testing at every use rather than at every
// assertion, which is a test on every string read in the program. What is
// traded instead is a program that asserted something false and got away with
// it, which throws here and throws in node one statement later.
const table: { [k: string]: string } = {};
const held = table["gone"]!;
console.log(held);
