// The `process` global beyond `argv`, `env` and the standard descriptors.
//
// A process identifier, a resident size and a clock reading are all different
// on every run, so what is checked of those is the shape and the arithmetic
// around them. What is fixed is the set of properties each answer has, and
// that is where an implementation drifts: node's `memoryUsage` has five names
// in one order and `resourceUsage` has sixteen.

console.log(typeof process.pid, typeof process.ppid, process.pid > 0);
console.log(process.arch, process.platform, typeof process.title);
console.log(process.cwd() === process.cwd(), typeof process.uptime());
// `execArgv` is node's own flags, which the runner passes and a compiled
// program has none of, so what is comparable is that it is an array of
// strings rather than how many it holds.
console.log(Array.isArray(process.execArgv), typeof process.execPath);
console.log(process.argv.length >= 2, typeof process.argv0);

console.log(Object.keys(process.memoryUsage()).join(","));
console.log(Object.keys(process.cpuUsage()).join(","));
console.log(Object.keys(process.resourceUsage()).join(","));
console.log(typeof process.memoryUsage().rss, process.memoryUsage().rss > 0);
console.log(typeof process.memoryUsage.rss());

// `hrtime` is a pair of seconds and a remainder under a second, and with a
// previous reading it is the difference. Both halves are integers.
const t = process.hrtime();
console.log(t.length, Number.isInteger(t[0]), Number.isInteger(t[1]), t[1] < 1e9);
const d = process.hrtime(t);
console.log(d[0] === 0, d[1] >= 0, typeof process.hrtime.bigint());

// The same reading twice never goes backwards, which is the whole point of a
// monotonic clock and is what a wall clock would not promise.
const a = process.hrtime.bigint();
const b = process.hrtime.bigint();
console.log(b >= a);

const before = process.cpuUsage();
let spin = 0;
for (let i = 0; i < 200000; i++) spin += i;
const after = process.cpuUsage(before);
console.log(spin > 0, after.user >= 0, after.system >= 0);

// tsc-diverges: TS2722
// `@types/node` marks `getuid`, `geteuid` and `getgroups` optional because
// Windows has none of them, so calling one without a guard is TS2722 there.
// Everything this compiler produces is a POSIX binary, where all three exist,
// and node runs these lines exactly as written.
console.log(process.getuid() === process.geteuid());
console.log(process.getgroups().length > 0);
console.log(process.umask() === process.umask());

// `exitCode` is `undefined` until something sets it, and setting it is what
// the process exits with. This one sets it back to zero so the file still
// passes; `examples/exit_status` is where a non-zero one is checked.
console.log(process.exitCode);
process.exitCode = 3;
console.log(process.exitCode);
process.exitCode = 0;
