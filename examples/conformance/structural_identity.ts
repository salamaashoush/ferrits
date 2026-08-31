// Reference equality through a structural type.
//
// TypeScript erases the coercion into one: `const sink: OutputSink =
// process.stdout` leaves `sink` and the stream one reference, so `===` is
// true. Here the value's layout is not the type's, so what a slot of that type
// holds is a witness, the value and the table of its methods bound to it. The
// witness is beside the value rather than being it, which is exactly the shape
// that loses identity if the comparison reads the wrong word.
//
// So the comparison reads the value the witness carries. Two coercions of one
// value are two witnesses and equal, a witness and the value it carries are
// equal, and two names for one object literal are equal because they are one
// object. `examples/conformance/structural.ts` is the calling half of this.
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
