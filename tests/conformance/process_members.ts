// `process` reached the ways a program that may run elsewhere reaches it:
// through a `const` it was read into, a member tested with `typeof`, a
// function read off it as a value, `listenerCount`, and a call through a key
// naming one of two methods.
const proc = globalThis.process;
const h = () => {};
// Not `warning`: node counts a listener of its own there unless it was
// started with warnings off, so the answer is node's flags'.
console.log(typeof proc?.on, typeof proc?.kill, proc.listenerCount("SIGINT"), proc.listenerCount("exit"), proc.listenerCount("beforeExit"));
proc.on("SIGINT", h);
proc.on("beforeExit", h);
console.log(proc.listenerCount("SIGINT"), proc.listenerCount("beforeExit"));
proc.off("SIGINT", h);
proc.off("beforeExit", h);
console.log(proc.listenerCount("SIGINT"), proc.listenerCount("beforeExit"));

function dying(signal: NodeJS.Signals): void {
  console.log("got", signal);
}
function listen(on: boolean): void {
  for (const signal of ["SIGUSR2"] as const) proc[on ? "on" : "off"](signal, dying);
  console.log("listening", proc.listenerCount("SIGUSR2"));
}
listen(true);
listen(false);

function alive(pid: number): boolean {
  const kill = globalThis.process?.kill;
  if (!kill) return true;
  try {
    kill(pid, "SIGCONT");
    return true;
  } catch (error) {
    return (error as { code?: string }).code !== "ESRCH";
  }
}
console.log(alive(2 ** 22 + 12345));

// A signal is a name or a number, `0` asking only whether the process is there.
try {
  process.kill(2 ** 22 + 12345, 0);
} catch (error) {
  console.log("signal 0:", (error as { code?: string }).code);
}
try {
  process.kill(process.pid, "SIGNOPE" as NodeJS.Signals);
} catch (error) {
  console.log((error as Error).name);
}
