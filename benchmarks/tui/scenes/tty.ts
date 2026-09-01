// node-comparable: nothing here is this compiler's own surface, so the gate
// runs node against this file on the same pty and requires the same bytes. That
// is what keeps the golden file node's answer rather than this compiler's.
//
// not-in-conformance: this half of `node:tty` needs a descriptor that is a
// terminal, and every gate that compares against node hands the program a
// pipe. `examples/conformance/tty.ts` is the half that can be compared there;
// this one is recorded, and what it was recorded against is node run on the
// same pty with the same size and the same `TERM`.
//
// Every answer here is node's, checked by hand at the time:
//
//   isTTY true, fd undefined, columns 80, rows 24, getWindowSize [80, 24],
//   getColorDepth 24 under COLORTERM=truecolor, hasColors(16) true,
//   the four cursor writes all true, isRaw false then true then false,
//   and process.stdout.fd 1 where the constructed stream has none.
import { ReadStream, WriteStream, isatty } from "node:tty";

const out = process.stdout;
const w = new WriteStream(1);

out.write(`isTTY ${w.isTTY} fd ${w.fd} columns ${w.columns} rows ${w.rows}\n`);
out.write(`window ${JSON.stringify(w.getWindowSize())}\n`);
out.write(`depth ${w.getColorDepth()} colours ${w.hasColors(16)} ${w.hasColors(1 << 24)}\n`);
out.write(`standard fd ${out.fd} isTTY ${out.isTTY} window ${JSON.stringify(out.getWindowSize())}\n`);
out.write(`isatty ${isatty(0)} ${isatty(1)} ${isatty(2)} ${isatty(4096)}\n`);

// The four cursor writes answer `true` and emit the sequences beside them,
// which is why this scene is a golden file rather than a list of booleans: what
// is being pinned is the bytes.
out.write(`moves ${w.cursorTo(4, 2)} ${w.moveCursor(1, 1)} ${w.clearLine(0)} ${w.clearScreenDown()}\n`);

const r = new ReadStream(0);
out.write(`raw ${r.isRaw}`);
r.setRawMode(true);
out.write(` ${r.isRaw}`);
r.setRawMode(false);
out.write(` ${r.isRaw}\n`);

// A descriptor that cannot be a terminal stream is refused, which is node's own
// rule: a regular file and a character device that is not a terminal are out,
// and a pipe is in and reports `isTTY: true` however untrue that is.
try {
  new WriteStream(4096);
  out.write("opened 4096\n");
} catch (e) {
  out.write(`refused ${e instanceof Error}\n`);
}
