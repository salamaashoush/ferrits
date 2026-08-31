// bun-diverges: bun's `readdirSync` hands back the order the filesystem kept
// the names in; node sorts them with `strcmp`, which is what libuv's `scandir`
// does, and so does this. The line that differs is the `readdirSync` one.
//
// `node:fs`, the synchronous half, in a directory of its own.
//
// Every failure here is a thrown `Error` whose message is node's, which is
// libuv's error table rather than `strerror`'s: `ENOENT: no such file or
// directory, open '/x'` and not `ENOENT: cannot open '/x': No such file or
// directory`. The four functions this surface used to have were written the
// second way, so the same missing file read differently depending on which
// half of `fs` a program used, and the messages below are what holds the two
// together.
import * as fs from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

const base = fs.mkdtempSync(join(tmpdir(), "tsllvm-fs-"));
console.log(base.startsWith(tmpdir()), fs.statSync(base).isDirectory());

// `recursive` is what separates two behaviours rather than a detail: without
// it a path that is already there is EEXIST.
fs.mkdirSync(join(base, "a/b/c"), { recursive: true });
console.log(fs.existsSync(join(base, "a/b/c")));
try {
  fs.mkdirSync(join(base, "a"));
} catch (e) {
  console.log((e as Error).message.replace(base, "<dir>"));
}

fs.writeFileSync(join(base, "f.txt"), "hello\n");
fs.appendFileSync(join(base, "f.txt"), "world\n");
console.log(JSON.stringify(fs.readFileSync(join(base, "f.txt"), "utf8")));

const st = fs.statSync(join(base, "f.txt"));
console.log(st.isFile(), st.isDirectory(), st.isSymbolicLink(), st.size);

fs.copyFileSync(join(base, "f.txt"), join(base, "g.txt"));
fs.renameSync(join(base, "g.txt"), join(base, "h.txt"));
// Node's order, which is `scandir`'s and not the directory's.
console.log(fs.readdirSync(base).join(","));

fs.symlinkSync(join(base, "f.txt"), join(base, "link"));
console.log(fs.readlinkSync(join(base, "link")) === join(base, "f.txt"));
console.log(fs.lstatSync(join(base, "link")).isSymbolicLink());
console.log(fs.statSync(join(base, "link")).isFile());
console.log(fs.realpathSync(join(base, "link")).endsWith("f.txt"));

fs.chmodSync(join(base, "f.txt"), 0o600);
console.log((fs.statSync(join(base, "f.txt")).mode & 0o777).toString(8));
fs.accessSync(join(base, "f.txt"), fs.constants.R_OK | fs.constants.W_OK);
console.log("access ok");

fs.truncateSync(join(base, "f.txt"), 5);
console.log(JSON.stringify(fs.readFileSync(join(base, "f.txt"), "utf8")));

// The descriptor half, which answers a number rather than a handle.
const fd = fs.openSync(join(base, "f.txt"), "r");
const buf = new Uint8Array(5);
console.log(fs.readSync(fd, buf, 0, 5, 0), new TextDecoder().decode(buf));
console.log(fs.fstatSync(fd).size);
fs.closeSync(fd);

try {
  fs.readFileSync(join(base, "missing"), "utf8");
} catch (e) {
  console.log((e as Error).message.replace(base, "<dir>"));
}
try {
  fs.rmSync(join(base, "a"));
} catch (e) {
  console.log((e as Error).message.replace(base, "<dir>"));
}

fs.rmSync(join(base, "a"), { recursive: true });
console.log(fs.existsSync(join(base, "a")));
// `force` is what makes a missing path not an error.
fs.rmSync(join(base, "nothing"), { force: true });
fs.rmSync(base, { recursive: true, force: true });
console.log(fs.existsSync(base));
