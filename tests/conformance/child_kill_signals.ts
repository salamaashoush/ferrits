// `subprocess.kill` takes a signal by name or by number, as `process.kill`
// does, and an unknown name is node's `TypeError`. Each child is killed once
// the one before it has exited, so the order is the program's own.
import { spawn } from "node:child_process";
const forward = (signal: NodeJS.Signals, child: ReturnType<typeof spawn>) => child.kill(signal);
const a = spawn("sleep", ["5"]);
a.on("exit", (code, signal) => {
  console.log("a", code, signal);
  const b = spawn("sleep", ["5"]);
  b.on("exit", (code2, signal2) => {
    console.log("b", code2, signal2);
    const c = spawn("sleep", ["5"]);
    c.on("exit", (code3, signal3) => console.log("c", code3, signal3, c.killed));
    try {
      c.kill("SIGNOPE" as NodeJS.Signals);
    } catch (e) {
      console.log((e as Error).name, (e as Error).message);
    }
    console.log(c.kill());
  });
  console.log(b.kill(9));
});
console.log(forward("SIGINT", a));
