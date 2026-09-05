// bun-diverges: bun centres a table's index column where node left-aligns it,
// so the two `console.table` calls at the end differ. The formatter those are
// built on is `examples/conformance/inspect.ts`, which records the same thing.
//
// The standard descriptors as the stream objects node exposes, and the
// `Console` class over a pair of them.
//
// `console.log` and `process.stdout.write` reach the same descriptor, and the
// order they come out in is what the first block checks: a console line is
// flushed when it ends and a stream write when it returns, so neither ever
// holds anything while the other runs.

process.stdout.write("direct write\n");
console.log("console line");
process.stdout.write("second\n");
console.error("to stderr");
process.stderr.write("stderr direct\n");

// `write` answers whether the caller may keep going without waiting, and here
// it always may: the write has happened by the time it returns, which is what
// node does on POSIX for a file, a pipe and a socket alike.
console.log(process.stdout.write("answered\n"));

// The descriptor numbers, which are the one thing about these that does not
// depend on what they are connected to.
//
// `fd` is optional here and a number in `@types/node`, because node's own
// `tty.WriteStream` carries no `fd` at all while `process.stdout` does; the
// assertions say which of the two these are and cost nothing under `tsc`.
console.log(process.stdout.fd!, process.stderr.fd!, process.stdin.fd!);

// `isTTY`, `columns` and `rows` are absent rather than false when the
// descriptor is not a terminal: node puts them on `tty.WriteStream`, and a
// redirected descriptor is a `Socket`. Run through a pipe, as the gate runs
// everything, all three are `undefined`.
console.log(process.stdout.isTTY, process.stdout.columns, process.stdout.rows);
console.log(process.stdin.isTTY);

// A `Console` is two streams and its own group depth. Every method is the
// global's, run against this object, so the two cannot disagree about how
// anything is written.
import { Console } from "node:console";

const c = new Console(process.stdout, process.stderr);
c.log("from a Console");
c.error("its error side");
c.group("grouped");
c.log("inside");
c.groupEnd();
c.log("out");

// The group depth belongs to the console, so the global one is untouched by
// what an instance did.
console.log("the global is unaffected");

// The label tables are the console's too.
c.count();
c.count();
c.table([{ a: 1 }]);

// With one stream both halves go to it, which is what node does when only
// `stdout` is given.
const only = new Console(process.stdout);
only.error("one stream, both halves");

// A method call is very often the last use of a console, and the bind has to
// hold a reference for the length of it: without one the release landed
// between the bind and the walk, and the output went to a freed object. This
// is that shape, with nothing after it.
const last = new Console(process.stdout, process.stderr);
last.group("g");
last.groupEnd();
last.table([{ a: 1 }]);
