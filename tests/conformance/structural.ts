// A value satisfying a type by having its methods, which is how a program
// says "anything I can write to" without naming what it is.
//
// The layout is not the value's here: `process.stdout` is a stream and the
// interface is two words of somebody else's shape. So what crosses is an
// object of the wanted layout holding the methods bound to the value, built
// where the concrete type is still in hand. A layout of data members is not
// this and stays exactly what it is, which is what keeps an options bag free.
import process from "node:process";

interface OutputSink {
  write(chunk: string): void;
}

function report(out: OutputSink, lines: readonly string[]): void {
  for (const line of lines) {
    out.write(line + "\n");
  }
}

// The three kinds of value that can satisfy one: a stream, an object literal
// with a method, and an object literal whose method was written as a property
// holding an arrow.
report(process.stdout, ["from stdout", "second line"]);

const collected: string[] = [];
const collector: OutputSink = {
  write(chunk: string): void {
    collected.push(chunk.trim());
  },
};
report(collector, ["one", "two", "three"]);
console.log(JSON.stringify(collected));

const arrow: OutputSink = {
  write: (chunk: string): void => {
    collected.push("arrow:" + chunk.trim());
  },
};
report(arrow, ["four"]);
console.log(JSON.stringify(collected));

// Held in a field and called through it, which is the shape a command-line
// program's io bag has.
interface Io {
  out: OutputSink;
  err: OutputSink;
}
const io: Io = { out: process.stdout, err: collector };
io.out.write("through a field\n");
io.err.write("kept\n");
console.log(JSON.stringify(collected));

// Chosen at run time, so the call cannot be devirtualised away.
function pick(useCollector: boolean): OutputSink {
  return useCollector ? collector : process.stdout;
}
pick(false).write("picked stdout\n");
pick(true).write("picked collector\n");
console.log(JSON.stringify(collected));

// A witness lives as long as whatever holds it, and one built in a loop is let
// go each time round.
for (let i = 0; i < 3; i++) {
  report(process.stdout, [`loop ${i}`]);
}
