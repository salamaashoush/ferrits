// `execSync` and `execFileSync`, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/child_process.ts -o /tmp/t
//   /tmp/t 40 && /tmp/t 80
//
// `live=` on the last line has to be the same at both sizes. Every run
// allocates outside the counted heap as well as in it: an argument vector, the
// buffer the arguments were copied into, the label a failure would name, and
// the two growing buffers the child's output arrives in. The failure paths are
// the ones worth measuring, because `tsi_throw_message` does not come back and
// anything still held when it is reached is held for good.
import { execFileSync, execSync } from "node:child_process";

const TURNS = Number(process.argv[2] ?? "40");

let seen = 0;
for (let i = 0; i < TURNS; i++) {
  seen += execSync("echo one").length;
  seen += execSync("echo two", { encoding: "utf8" }).length;
  seen += execSync("cat", { encoding: "utf8", input: "fed" }).length;
  seen += execSync("pwd", { encoding: "utf8", cwd: "/tmp" }).length;
  seen += execFileSync("echo", ["a", "b"], { encoding: "utf8" }).length;
  seen += execFileSync("pwd", { encoding: "utf8" }).length;

  // A command that ran and failed, which raises with the child's own standard
  // error in the message.
  try {
    execSync("echo bad 1>&2; exit 1");
  } catch (e) {
    seen += (e as Error).message.length;
  }
  // And one that could not be started at all, which is the other shape.
  try {
    execFileSync("no-such-binary-xyz", ["a"]);
  } catch (e) {
    seen += (e as Error).message.length;
  }
}
console.log("seen:", seen > 0);
