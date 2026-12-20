// engine-lacks: wasi a user identity, `getuid` and its siblings answering zero and the setters throwing `ENOSYS`
// bun-diverges: bun names the syscall and its own error class where node names
// neither. A failed `setuid` is `Error: EPERM, Operation not permitted` under
// node and `SystemError: setuid() failed: EPERM: Operation not permitted`
// under bun; node is the reference the contract names. Bun also answers the
// machine's own memory for `constrainedMemory` where node answers what the
// control group allows.
// The `process` global beyond `argv`, `env` and the standard descriptors.
//
// A process identifier, a resident size and a clock reading are all different
// on every run, so what is checked of those is the shape and the arithmetic
// around them. What is fixed is the set of properties each answer has, and
// that is where an implementation drifts: node's `memoryUsage` has five names
// in one order and `resourceUsage` has sixteen.

import { totalmem } from "node:os";
import {
  isInternalThread,
  isMainThread,
  threadId,
  threadName,
} from "node:worker_threads";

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
// passes; `tests/exit_status` is where a non-zero one is checked.
console.log(process.exitCode);
process.exitCode = 3;
console.log(process.exitCode);
process.exitCode = 0;

// tsc-diverges: TS2722
// tsc-diverges: TS2339
// `@types/node` marks the credential setters optional for the same reason it
// marks the getters optional above, Windows having none of them, and it does
// not declare `initgroups` at all though node has it. Everything this compiler
// produces is a POSIX binary and node runs these lines exactly as written.
//
// The credentials. Each takes a number or a name, and each fails the same way
// node's does under an unprivileged user: the code is libuv's and the text is
// `strerror`'s, which is not the pair a failed `fs` call prints. An identifier
// that is not there is its own message and never reaches the syscall.
const attempt = (f: () => void) => {
  try {
    f();
    console.log("ok");
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
};
attempt(() => process.setuid(0));
attempt(() => process.seteuid(0));
attempt(() => process.setgid(0));
attempt(() => process.setegid(0));
attempt(() => process.setgroups([0]));
attempt(() => process.initgroups("root", 0));
attempt(() => process.setuid("ferrits-no-such-user"));
attempt(() => process.setgid("ferrits-no-such-group"));
attempt(() => process.initgroups("root", "ferrits-no-such-group"));

// What the control group allows, which is what a program sizing a cache inside
// a container reads rather than the machine's total. The number is the
// machine's own, so what is printed is what has to be true of it: node answers
// `UINT64_MAX` where nothing limits this process, and a limit where something
// does, and a limit is something the machine could hold.
//
// Node's documentation says zero for the first of those and node answers
// `UINT64_MAX`; `systemd-run --user --scope -p MemoryMax=100M` is a limited
// cgroup to see the other half in.
const allowed = process.constrainedMemory();
console.log("constrained:", typeof allowed);
console.log("unlimited, or a limit this machine could hold:",
            allowed === 2 ** 64 || (allowed > 0 && allowed <= totalmem()));

// `node:worker_threads`, whose main-thread half is four constants. A program
// compiled here cannot make a worker, so it is always the main thread and
// these are node's own answers for it rather than a stand-in for one.
console.log("main thread:", isMainThread, threadId,
            JSON.stringify(threadName), isInternalThread);
