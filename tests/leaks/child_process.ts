// `execSync` and `execFileSync`, at two sizes.
//
//   ./target/release/ferrits build --stats tests/leaks/child_process.ts -o /tmp/t
//   /tmp/t 40 && /tmp/t 80
//
// `live=` on the last line has to be the same at both sizes. Every run
// allocates outside the counted heap as well as in it: an argument vector, the
// buffer the arguments were copied into, the label a failure would name, and
// the two growing buffers the child's output arrives in. The failure paths are
// the ones worth measuring, because `tsi_throw_message` does not come back and
// anything still held when it is reached is held for good.
//
// Forty and eighty in the gate as well: each turn starts several processes,
// and at five hundred and a thousand that was a minute on a Mac, where a spawn
// costs node and this runtime alike 2.2 ms.
// turns: 40 80
import { exec, execFile, execFileSync, execSync, spawn } from "node:child_process";

const TURNS = Number(process.argv[2] ?? "40");

function once(run: (done: () => void) => void): Promise<void> {
  return new Promise<void>((resolve) => run(() => resolve()));
}

let seen = 0;
for (let i = 0; i < TURNS; i++) {
  // `spawn`, which holds the most: a child on the live list, two streams the
  // poller drives, a writable over a socket, and four listener lists released
  // at `close` rather than when the count falls. The one that never starts is
  // the other shape, where nothing is registered and the failure is deferred.
  await once((done) =>
    spawn("echo", ["one"]).on("close", () => {
      seen += 1;
      done();
    }),
  );
  await once((done) => {
    const c = spawn("cat", []);
    c.stdout.on("data", (d) => {
      seen += d.length;
    });
    c.on("close", () => done());
    c.stdin.write(Buffer.from("fed"));
    c.stdin.end();
  });
  await once((done) =>
    spawn("no-such-binary-xyz", ["a"]).on("close", () => {
      seen += 1;
      done();
    }),
  );

  // The asynchronous two, which hold the callback across a pool thread and
  // build both outputs whichever way the run went.
  await once((done) =>
    exec("echo one", (e, out) => {
      seen += out.length + (e === null ? 0 : 1);
      done();
    }),
  );
  await once((done) =>
    exec("echo bad 1>&2; exit 1", (e, out, bad) => {
      seen += (e === null ? 0 : e.message.length) + out.length + bad.length;
      done();
    }),
  );
  // The options form of each, which materialises a `cwd` string the call has
  // to let go of whether or not the child ever started.
  await once((done) =>
    exec("pwd", { cwd: "/tmp" }, (e, out) => {
      seen += out.length + (e === null ? 0 : 1);
      done();
    }),
  );
  await once((done) =>
    execFile("pwd", [], { cwd: "/tmp" }, (e, out) => {
      seen += out.length + (e === null ? 0 : 1);
      done();
    }),
  );
  await once((done) =>
    execFile("echo", ["a"], (e, out) => {
      seen += out.length + (e === null ? 0 : 1);
      done();
    }),
  );
  await once((done) =>
    execFile("no-such-binary-xyz", ["a"], (e) => {
      seen += e === null ? 0 : e.message.length;
      done();
    }),
  );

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
