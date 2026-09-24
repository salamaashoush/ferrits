// A condition whose type is one literal is a condition: `tsc` takes `if (x)`
// over a `false`, and a truth test narrows a boolean binding nothing writes
// to the literal it proved. `&&` and `||` over a left that can only be one
// of the two keep nothing on the branch the literal rules out.
//
// A property is not narrowed that way, because a call can change it between
// the test and the read: `close()` makes `closed` true inside a loop that
// tested it false.

const d = Math.random() > 2;
if (!d) {
  if (d) console.log("unreachable");
  else console.log("false branch");
  console.log(d && 1, d || "x");
} else {
  console.log(d && "y", d || "z");
}
const s = "x" as const;
if (s) console.log("s", s && 2, s || 3);
const empty = "" as const;
console.log(empty || 5, JSON.stringify(empty && 5));
const zero = 0 as const;
console.log(zero ? "yes" : "no", zero || "z", zero && "never");

class Window {
  closed = false;
  close(): void {
    this.closed = true;
  }
}
const w = new Window();
let frame = 0;
while (!w.closed && frame < 5) {
  frame++;
  if (frame === 2) w.close();
  if (w.closed) {
    console.log("closed at", frame);
    break;
  }
}

let running = true;
const stop = (): void => {
  running = false;
};
while (running) {
  stop();
  if (!running) console.log("stopped");
}
