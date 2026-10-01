// exits: 3
// engine-lacks: wasi a process to signal, a module having no pid of its own
// engine-lacks: browser a process to signal, a page having no pid of its own
// `process.on` for a signal named by a variable and by a literal, `once`,
// `off`, and `exit`, which runs with the status the process leaves with.

const proc = globalThis.process;
const seen: string[] = [];
const forward = (signal: string) => { seen.push(signal); };
const signals = ["SIGUSR1", "SIGUSR2"];
for (const signal of signals) proc.on(signal, forward);
proc.once("SIGHUP", (s) => seen.push("once:" + s));
proc.on("exit", (code) => console.log("exit listener", code, seen.join(",")));
process.kill(process.pid, "SIGUSR1");
process.kill(process.pid, "SIGHUP");
setTimeout(() => {
  process.kill(process.pid, "SIGUSR2");
  setTimeout(() => {
    for (const name of signals) proc.off(name, forward);
    console.log("seen", seen.join(","));
    process.exitCode = 3;
  }, 20);
}, 20);
