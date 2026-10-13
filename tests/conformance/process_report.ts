// `process.report.getReport()`: the header of node's diagnostic report, as far
// as it is a fact about the machine and the process rather than about node.
//
// Every value in it belongs to the machine, the process or the moment, so what
// is printed is what holds on all of them. Two things are where an
// implementation drifts. `dumpEventTime` is local time under a `Z`, which is
// what node writes whatever the zone is. And the two glibc keys are absent on
// a C library that is not glibc rather than `undefined`, which is the test a
// program reading them is making: `Object.keys` has to agree with the read.
//
// node types the report as `object`, so a program reads it through an
// assertion, and the assertion below names every key this compiler builds.

interface Header {
  event: string;
  trigger: string;
  filename: string | null;
  dumpEventTime: string;
  dumpEventTimeStamp: string;
  processId: number;
  cwd?: string;
  glibcVersionRuntime?: string;
  glibcVersionCompiler?: string;
  wordSize: number;
  arch: string;
  platform: string;
  osName: string;
  osRelease: string;
  osVersion: string;
  osMachine: string;
  host: string;
}

const report = process.report.getReport() as { header: Header };
const h = report.header;

console.log(typeof report, typeof h);
console.log(typeof process.report, process.report ? "there" : "absent");
console.log(h.event, h.trigger, h.filename);

console.log(/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(h.dumpEventTime));
const stamp = Number(h.dumpEventTimeStamp);
console.log(/^\d+$/.test(h.dumpEventTimeStamp), Math.abs(stamp - Date.now()) < 60_000);

// The wall clock of the instant, not its UTC fields. Node reads the clock
// once for each of the two, so the second may have turned between them.
function two(n: number): string {
  return String(n).padStart(2, "0");
}
function wall(ms: number): string {
  const d = new Date(ms);
  const day = `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
  return `${day}T${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}Z`;
}
console.log(h.dumpEventTime === wall(stamp) || h.dumpEventTime === wall(stamp - 1000));

console.log(h.processId === process.pid, h.cwd === process.cwd());
console.log(h.wordSize === 32 || h.wordSize === 64, h.arch === process.arch, h.platform === process.platform);
console.log(typeof h.osName, typeof h.osRelease, typeof h.osVersion, typeof h.osMachine, typeof h.host);

// Both or neither, each shaped like a version where it is there.
const runtime = h.glibcVersionRuntime;
const compiler = h.glibcVersionCompiler;
console.log((runtime === undefined) === (compiler === undefined));
console.log(runtime === undefined || /^\d+\.\d+$/.test(runtime), compiler === undefined || /^\d+\.\d+$/.test(compiler));

// node's order, among the keys built here. The glibc pair is left out of the
// line because whether it is there is the machine's, and then held to its
// place, which is straight after `cwd`.
const built = new Set([
  "event", "trigger", "filename", "dumpEventTime", "dumpEventTimeStamp", "processId", "cwd",
  "glibcVersionRuntime", "glibcVersionCompiler", "wordSize", "arch", "platform", "osName",
  "osRelease", "osVersion", "osMachine", "host",
]);
const keys = Object.keys(h).filter((k: string): boolean => built.has(k));
console.log(keys.filter((k: string): boolean => !k.startsWith("glibc")).join(","));
console.log(keys.includes("glibcVersionRuntime") === (runtime !== undefined));
const at = keys.indexOf("cwd");
console.log(runtime === undefined || (keys[at + 1] === "glibcVersionRuntime" && keys[at + 2] === "glibcVersionCompiler"));

// The shape a program probing for musl writes: the global reached through
// `globalThis`, every link optional, and a type naming only what it reads.
function glibc(): string | undefined {
  try {
    const probed = globalThis.process?.report?.getReport() as { header?: { glibcVersionRuntime?: string } };
    return probed.header?.glibcVersionRuntime;
  } catch {
    return undefined;
  }
}
console.log(glibc() === runtime);
