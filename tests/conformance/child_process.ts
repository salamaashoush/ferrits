// bun-diverges: bun writes `Executable not found in $PATH: "x"` where node
// writes `spawnSync x ENOENT` for the synchronous half and `spawn x ENOENT`
// for the other, and for a `spawn` that never started it leaves `exitCode`
// null and closes with an undefined signal where node leaves the negative
// errno and a null one. Node is the reference the contract names and every
// other line here agrees.
//
// tsc-diverges: TS18047 -- `@types/node` types a child's three descriptors as
// nullable, because node's `stdio` option can replace one with something that
// is not a stream. That option is refused here, so all three are always there
// and a program narrowing them would be narrowing nothing.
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
import { exec, execFile, execFileSync, execSync, spawn } from "node:child_process";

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

// `spawn`, which is the streaming one: the child's output arrives as it is
// written and its exit arrives as an event.
//
// The order is node's and `close` is not `exit` said twice: `exit` fires where
// the child is reaped and `close` where its output streams have ended as well.
// One of them reports a code with a null signal and the other a null code with
// the signal's name, and never both.
function watched(
  file: string,
  args: string[],
  go: (c: ReturnType<typeof spawn>, seen: string[]) => void,
): Promise<string> {
  return new Promise<string>((done) => {
    const seen: string[] = [];
    const c = spawn(file, args);
    c.on("spawn", () => seen.push("spawn"));
    c.on("error", (e) => seen.push("error:" + e.message));
    c.on("exit", (code, signal) => seen.push("exit:" + code + "/" + signal));
    c.on("close", (code, signal) => {
      seen.push("close:" + code + "/" + signal);
      seen.push("then:" + c.exitCode + "/" + c.signalCode + "/" + c.killed);
      done(seen.join(" | "));
    });
    go(c, seen);
  });
}

console.log("ran:", await watched("sh", ["-c", "echo out; echo err 1>&2; exit 3"], (c, seen) => {
  c.stdout.on("data", (d) => seen.push("out:" + d.toString().trim()));
  c.stderr.on("data", (d) => seen.push("err:" + d.toString().trim()));
}));

// A signal reports the signal and a null code, and `killed` is the send rather
// than the outcome.
console.log("killed:", await watched("sleep", ["5"], (c) => {
  setTimeout(() => {
    c.kill();
  }, 20);
}));

// One that cannot start fires `error`, never fires `exit`, and closes with the
// negative errno, which is also what `exitCode` is left holding.
console.log("missing:", await watched("no-such-binary-xyz", [], () => {}));

// The writable half reaches the child.
console.log("fed:", await watched("cat", [], (c, seen) => {
  c.stdout.on("data", (d) => seen.push("back:" + d.toString()));
  c.stdin.write(Buffer.from("through stdin"));
  c.stdin.end();
}));

// `close` waits for the streams, which a grandchild holding one open after the
// child has gone is what shows: the late chunk arrives between the two.
console.log("late:", await watched("sh", ["-c", "(sleep 0.06; echo late) & exit 4"], (c, seen) => {
  c.stdout.on("data", (d) => seen.push("out:" + d.toString().trim()));
}));

// The options sit between the command and the callback, which is node's shape
// and the one arity a parameter list cannot say on its own. Both arities of
// both members, so the slot that goes is exercised either way.
await new Promise<void>((done) => {
  exec("pwd", { cwd: "/tmp" }, (err, out) => {
    console.log("exec cwd:  ", err === null, out.trim());
    exec("echo plain", (e2, o2) => {
      console.log("exec plain:", e2 === null, o2.trim());
      execFile("pwd", [], { cwd: "/usr" }, (e3, o3) => {
        console.log("file cwd:  ", e3 === null, o3.trim());
        execFile("echo", ["hi"], (e4, o4) => {
          console.log("file plain:", e4 === null, o4.trim());
          done();
        });
      });
    });
  });
});
