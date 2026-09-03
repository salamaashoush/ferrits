// bun-diverges: bun writes `Executable not found in $PATH: "x"` where node
// writes `spawnSync x ENOENT` for the synchronous half and `spawn x ENOENT`
// for the other. Node is the reference the contract names and every other line
// here agrees.
//
// `node:child_process`'s synchronous half, which is what a build script uses.
//
// `execSync` runs a command line through `/bin/sh`; `execFileSync` runs a file
// with its arguments and no shell between, so a value from outside the program
// cannot become a second command. Both answer what the child wrote to its
// standard output, as a `Buffer` or as a string where an encoding was written,
// which is the rule `readFileSync` follows and for the same reason.
//
// The child's standard error is forwarded as it arrives *and* kept: the `oops`
// below appears on this program's own error stream, and the message a failure
// throws carries what the child wrote there.
import { exec, execFile, execFileSync, execSync } from "node:child_process";

const bytes = execSync("echo hello");
console.log("bytes:", bytes.length, JSON.stringify(bytes.toString()));
console.log("text:", JSON.stringify(execSync("echo hello", { encoding: "utf8" })));

// The shell is a shell: a pipeline, a redirection and a semicolon all mean
// what they mean there.
console.log("shell:", JSON.stringify(execSync("echo oops 1>&2; echo ok", { encoding: "utf8" })));
console.log("pipeline:", JSON.stringify(execSync("echo abc | tr a-z A-Z", { encoding: "utf8" })));

// Where it runs, and what it reads. Nothing is fed where nothing was given,
// which is node's answer rather than this program's own input.
console.log("cwd:", JSON.stringify(execSync("pwd", { encoding: "utf8", cwd: "/tmp" }).trim()));
console.log("input:", JSON.stringify(execSync("cat", { encoding: "utf8", input: "fed in" })));
console.log("no input:", JSON.stringify(execSync("cat", { encoding: "utf8" })));

// More than one pipe's worth, which is the case a single read would have
// truncated and two pipes read in turn would have deadlocked on.
console.log("big:", execSync("head -c 200000 /dev/zero").length);

// `execFileSync`, whose arguments are arguments: the spaces in the second one
// are its own and no shell sees them.
console.log("file:", JSON.stringify(execFileSync("echo", ["a b", "c"], { encoding: "utf8" })));
console.log("file, no args:", JSON.stringify(execFileSync("pwd", { encoding: "utf8", cwd: "/" })));

// What a failure says. The exit code is not on the error here, there being one
// `Error` class, so a program reading `e.status` is a compile error naming the
// property rather than a wrong answer; the message is node's word for word.
function failing(run: () => void): string {
  try {
    run();
    return "no error";
  } catch (e) {
    return (e as Error).message;
  }
}
console.log("nonzero:", JSON.stringify(failing(() => execSync("exit 3"))));
console.log("with stderr:", JSON.stringify(failing(() => execSync("echo bad 1>&2; exit 5"))));
console.log("not there:", JSON.stringify(failing(() => execFileSync("no-such-binary-xyz", [] as string[]))));
console.log("file nonzero:", JSON.stringify(failing(() => execFileSync("sh", ["-c", "exit 2"]))));

// The asynchronous two, which are the same run on a pool thread with the
// outcome handed to a callback rather than raised. Node's shape differs from
// the synchronous one in three ways, each of them here: the callback takes
// `(error, stdout, stderr)` and is given all three even where the command
// failed, both outputs are strings where `execSync` answers a `Buffer`, and
// the standard error is captured without also being forwarded, so nothing the
// children below write to it appears above.
function once(run: (done: () => void) => void): Promise<void> {
  return new Promise<void>((resolve) => run(() => resolve()));
}

await once((done) =>
  exec("echo out; echo err 1>&2", (e, out, bad) => {
    console.log("exec:", String(e), JSON.stringify(out), JSON.stringify(bad));
    done();
  }),
);
await once((done) =>
  exec("echo o; echo e 1>&2; exit 7", (e, out, bad) => {
    console.log("exec failed:", e ? JSON.stringify(e.message) : "none");
    console.log("and still both outputs:", JSON.stringify(out), JSON.stringify(bad));
    done();
  }),
);
await once((done) =>
  execFile("echo", ["a b", "c"], (e, out) => {
    console.log("execFile:", String(e), JSON.stringify(out));
    done();
  }),
);
await once((done) =>
  execFile("no-such-binary-xyz", [] as string[], (e) => {
    // `spawn` here where the synchronous half says `spawnSync`, which is
    // node's wording for each.
    console.log("execFile not there:", e ? JSON.stringify(e.message) : "none");
    done();
  }),
);
