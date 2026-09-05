// bun-diverges: bun's `new tty.WriteStream(fd)` answers a stream over a pipe
// where node refuses one and where this refuses one, and the stream it answers
// reports `isTTY: false`. Node's rule is libuv's: a regular file and a
// character device that is not a terminal are refused, a pipe is taken, and the
// stream then claims `isTTY: true` however untrue that is. Node is the
// reference the contract names, so node's is what is reproduced.
//
// `node:tty`, over descriptors that are not terminals.
//
// Which is the half a differential test can see: this file's output is captured
// to a file, so standard output is a pipe under both engines and every question
// about a terminal has to answer the way it does when there is none. The other
// half needs a pty and is in `benchmarks/tui/scenes/tty.ts`, recorded there
// because node cannot be run against it in this gate.
import { isatty, ReadStream, WriteStream } from "node:tty";

// `isatty` answers `false` for a descriptor that is not open at all rather than
// raising, which is what the call itself does.
console.log("stdout:", isatty(1), "stderr:", isatty(2));
console.log("closed:", isatty(4096));

// The properties a stream only has when its descriptor is a terminal are absent
// rather than false, which is node's own shape: they live on `tty.WriteStream`
// and not on the `Socket` a redirected descriptor gets.
console.log("isTTY:", process.stdout.isTTY, process.stderr.isTTY);
console.log("size:", process.stdout.columns, process.stdout.rows);

// `getColorDepth` and `hasColors` are not compared here: node puts them on
// `tty.WriteStream` alone, so reading either through a pipe is a `TypeError`
// there and an answer here. That is a surface this one has and node's has not,
// which the contract allows; `benchmarks/tui/scenes/tty.ts` is where the answer
// is checked, on a descriptor that is a terminal and where node has them too.

// Constructing one over a descriptor that is not a terminal is refused. Node
// raises a `SystemError` naming `ERR_TTY_INIT_FAILED` and this raises an
// `Error` saying so in a sentence, so what both agree on is that it raised.
try {
  const w = new WriteStream(1);
  console.log("opened a stream over a pipe:", w.isTTY);
} catch (e) {
  console.log("WriteStream refused:", e instanceof Error);
}
try {
  const r = new ReadStream(0);
  console.log("opened a reader over a pipe:", r.isTTY);
} catch (e) {
  console.log("ReadStream refused:", e instanceof Error);
}
