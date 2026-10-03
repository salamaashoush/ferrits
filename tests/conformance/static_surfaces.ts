// A builtin's static side read as a value, `const b = Buffer`, is a
// namespace: its members are found by name, `typeof` answers what node does,
// and a namespace of constants is read by a name known as the program runs.
import * as os from "node:os";

const b: typeof Buffer | undefined = Buffer;
if (b) console.log(b.from("hi").toString("hex"), b.concat([b.from("a"), b.from("b")]).toString());
console.log(typeof Buffer, typeof Math, typeof JSON);
const m = Math;
console.log(m.max(1, 2), m.floor(2.5));

function code(signal: NodeJS.Signals | null) {
  return 128 + (signal ? (os.constants.signals[signal] ?? 0) : 0);
}
console.log(code("SIGHUP"), code("SIGTERM"), code(null), code("SIGNOPE" as NodeJS.Signals));
