// The `process` members a program reaches for in a loop rather than once.
//
// `process.env` is the interesting one: node's is a proxy over `getenv`, so a
// read is a trap and a syscall-shaped lookup every time, and here it is the
// hash table the environment was read into at start-up. `hrtime` is the other,
// because instrumenting anything means calling it twice per measurement.
const N = 200000;
let sink = 0;

for (let i = 0; i < 2000; i++) sink += process.pid;
sink = 0;

const start = Date.now();
for (let i = 0; i < N; i++) {
  sink += (process.env["PATH"] ?? "").length;
  sink += (process.env["NOT_SET_ANYWHERE"] ?? "x").length;
  sink += process.pid > 0 ? 1 : 0;
  sink += process.arch.length;
  sink += process.platform.length;
  const t = process.hrtime();
  // The seconds are an arbitrary origin: node counts from an unspecified
  // point and bun from the start of the process, so only the shape is the
  // same everywhere.
  sink += t.length;
  sink += t[1]! >= 0 ? 1 : 0;
  sink += process.hrtime.bigint() > 0n ? 1 : 0;
}
console.log("nodeproc:" + (Date.now() - start));
console.log("check:" + sink);
