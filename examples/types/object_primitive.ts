// tsc-rejects: TS2322
// tsllvm-refuses: found `number`
//
// `object` says a value is not a primitive, so a number is not one. Mapping it
// to `unknown` was tried and this is what it costs: `unknown` admits a number,
// so the annotation would license a layout the program never wrote. Accepting
// a program `tsc` rejects is the one direction the contract forbids, which is
// why this probe declares the code `tsc` reports rather than being a program
// `tsc` is clean on.
//
// `examples/conformance/object_type.ts` is the other half: everything `object`
// does admit, running byte for byte as node and bun run it.

const x: object = 5;
console.log(typeof x);
