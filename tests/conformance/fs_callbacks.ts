// engine-lacks: wasi a symlink to an absolute path, which the sandbox refuses as a way out of it
// bun-diverges: bun hands `symlink`'s callback `undefined` where node and
// every other one of these hand it `null`, and a program comparing against
// either can tell.
//
// `fs`'s callback forms, which node documents as the ones not to use.
//
// Every one of them is `fs/promises`'s call of the same name with a reaction
// on the end, so what they answer, what they refuse and the words a failure
// carries are the promise half's and cannot drift from it. What the callback
// shape adds is node's two rules: `null` in the first parameter where nothing
// went wrong, `undefined` in the second where something did, and the callback
// never runs in the turn that registered it.
import {
  access,
  appendFile,
  chmod,
  copyFile,
  lstat,
  mkdir,
  mkdtempSync,
  readFile,
  readdir,
  readlink,
  realpath,
  rename,
  rm,
  rmSync,
  rmdir,
  stat,
  symlink,
  truncate,
  unlink,
  writeFile,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";

const base = mkdtempSync(join(tmpdir(), "ferrits-fs-cb-"));
const clean = (s: string) => s.replaceAll(base, "<dir>");

// Nothing runs in the turn that registered it, which is node's rule for all of
// these and what makes them safe to register in a loop.
const order: string[] = [];
await new Promise<void>((done) => {
  stat(base, (err) => {
    order.push("callback");
    console.log("order:", order.join(" "), String(err));
    done();
  });
  order.push("after the call");
});

const file = join(base, "a.txt");
function step(run: (done: () => void) => void): Promise<void> {
  return new Promise<void>((done) => run(() => done()));
}

await step((done) =>
  writeFile(file, "one", (err) => {
    console.log("writeFile:", String(err));
    done();
  }),
);
await step((done) =>
  appendFile(file, " two", (err) => {
    console.log("appendFile:", String(err));
    done();
  }),
);
await step((done) =>
  readFile(file, (err, data) => {
    console.log("readFile:", String(err), data.length, data.toString());
    done();
  }),
);
await step((done) =>
  stat(file, (err, st) => {
    console.log("stat:", String(err), st.size, st.isFile());
    done();
  }),
);
await step((done) =>
  chmod(file, 0o600, (err) => {
    console.log("chmod:", String(err));
    done();
  }),
);
await step((done) =>
  truncate(file, 3, (err) => {
    console.log("truncate:", String(err));
    done();
  }),
);
await step((done) =>
  copyFile(file, join(base, "b.txt"), (err) => {
    console.log("copyFile:", String(err));
    done();
  }),
);
await step((done) =>
  rename(join(base, "b.txt"), join(base, "c.txt"), (err) => {
    console.log("rename:", String(err));
    done();
  }),
);
await step((done) =>
  symlink(file, join(base, "link"), (err) => {
    console.log("symlink:", String(err));
    done();
  }),
);
await step((done) =>
  readlink(join(base, "link"), (err, target) => {
    console.log("readlink:", String(err), basename(target));
    done();
  }),
);
await step((done) =>
  lstat(join(base, "link"), (err, st) => {
    console.log("lstat:", String(err), st.isSymbolicLink());
    done();
  }),
);
await step((done) =>
  realpath(file, (err, p) => {
    console.log("realpath:", String(err), basename(p));
    done();
  }),
);
await step((done) =>
  mkdir(join(base, "sub"), (err) => {
    console.log("mkdir:", String(err));
    done();
  }),
);
await step((done) =>
  access(join(base, "sub"), (err) => {
    console.log("access:", String(err));
    done();
  }),
);
await step((done) =>
  readdir(base, (err, names) => {
    console.log("readdir:", String(err), names.sort().join(","));
    done();
  }),
);
await step((done) =>
  rmdir(join(base, "sub"), (err) => {
    console.log("rmdir:", String(err));
    done();
  }),
);
await step((done) =>
  unlink(join(base, "c.txt"), (err) => {
    console.log("unlink:", String(err));
    done();
  }),
);
await step((done) =>
  rm(join(base, "link"), (err) => {
    console.log("rm:", String(err));
    done();
  }),
);

// A failure hands the callback the error node's own words describe and leaves
// the value parameter absent, which is falsy here and under node alike. The
// parameter is declared as the value rather than as `value | undefined`,
// because that is how `@types/node` declares it and a program tsc accepts has
// to compile here.
await step((done) =>
  stat(join(base, "gone"), (err, st) => {
    console.log("missing:", err ? clean(err.message) : "none", !st);
    done();
  }),
);
await step((done) =>
  readFile(join(base, "gone"), (err, data) => {
    console.log("unreadable:", err ? clean(err.message) : "none", !data);
    done();
  }),
);
await step((done) =>
  mkdir(join(base, "gone", "deeper"), (err) => {
    console.log("unmakeable:", err ? clean(err.message) : "none");
    done();
  }),
);

rmSync(base, { recursive: true, force: true });
