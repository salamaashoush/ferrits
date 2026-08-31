// irreconcilable: no flag reproduces the JavaScript answer here.
//
// A value satisfies a structural type by having its methods, and the layout is
// not the value's, so what crosses is a witness: an object of the wanted
// layout holding those methods bound to the value. Calling through it reaches
// the value, which is what `examples/conformance/structural.ts` pins.
//
// What the witness is not is the value. TypeScript erases the coercion, so
// `sink === process.stdout` is true there and two coercions of one value are
// one object; here each is an object of its own and both comparisons answer
// false. The value itself is still one value: the witnesses hold the same
// receiver, so writing through either reaches the same stream.
//
// Keeping identity would mean the value carrying its own method table, which
// is two words on every object of a type any interface names, paid whether or
// not the program ever writes one. `ROADMAP.md` has that under "Next".
import process from "node:process";

interface OutputSink {
  write(chunk: string): void;
}

const sink: OutputSink = process.stdout;
const again: OutputSink = process.stdout;

// The writes agree with node: one stream, whichever witness reaches it.
sink.write("through the first\n");
again.write("through the second\n");

// The comparisons do not.
console.log(sink === again);
console.log(sink === (process.stdout as OutputSink));

// An object literal is its own value and keeps its identity, which is the half
// of this that does agree.
const own: OutputSink = {
  write(chunk: string): void {
    process.stdout.write(chunk);
  },
};
const same: OutputSink = own;
console.log(own === same);
