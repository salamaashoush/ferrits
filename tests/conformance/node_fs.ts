// engine-lacks: wasi file modes, which a `stat` there answers without permission bits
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
import type { Dirent } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";

const base = fs.mkdtempSync(join(tmpdir(), "ferrits-fs-"));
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

// The bytes, which is what node answers where nothing said how to read them.
// A `Buffer` is a `Uint8Array` at run time, so this is the same object the
// rest of the surface takes, and the length is bytes rather than characters.
const raw = fs.readFileSync(join(base, "f.txt"));
console.log(raw.length, raw[0], raw[raw.length - 1], raw instanceof Uint8Array);

// And the other way: bytes a program has, written without going through a
// string, which is the shape anything that is not text has.
const bin = join(base, "bin");
fs.writeFileSync(bin, new Uint8Array([0, 1, 127, 128, 255]));
const back = fs.readFileSync(bin);
console.log(back.length, back[0], back[3], back[4]);
// Appending them, and a typed array whose elements are not bytes: node writes
// what is underneath, so four bytes and not one.
fs.appendFileSync(bin, new Uint8Array([7]));
console.log(fs.readFileSync(bin).length);
fs.writeFileSync(bin, new Uint32Array([1]));
console.log(fs.readFileSync(bin).length);

// The encodings, which are `Buffer`'s own and so are all of node's.
fs.writeFileSync(bin, "hé");
console.log(fs.readFileSync(bin, "hex"));
console.log(fs.readFileSync(bin, "base64"));
console.log(fs.readFileSync(bin, "latin1"));
console.log(JSON.stringify(fs.readFileSync(bin, { encoding: "utf8" })));
// A string spelled in one, which node decodes before it writes.
fs.writeFileSync(bin, "48656c6c6f", "hex");
console.log(fs.readFileSync(bin, "utf8"));
fs.appendFileSync(bin, "IQ==", "base64");
console.log(fs.readFileSync(bin, "utf8"));

// A write is an overwrite in place followed by a truncation, rather than an
// `O_TRUNC` that empties the file first: the second frees every page before a
// byte is written and the write then allocates them all again. What that makes
// worth checking is the shortening, which `O_TRUNC` got for nothing and this
// has to do: every one of these is shorter than what it replaces, and the last
// is longer again.
fs.writeFileSync(bin, "aaaaaaaaaaaaaaaaaaaa");
fs.writeFileSync(bin, "bb");
console.log(fs.statSync(bin).size, JSON.stringify(fs.readFileSync(bin, "utf8")));
fs.writeFileSync(bin, new Uint8Array([1]));
console.log(fs.statSync(bin).size, fs.readFileSync(bin)[0]);
fs.writeFileSync(bin, "");
console.log(fs.statSync(bin).size);
fs.appendFileSync(bin, "xyz");
console.log(fs.statSync(bin).size, JSON.stringify(fs.readFileSync(bin, "utf8")));
fs.writeFileSync(bin, "longer than xyz again");
console.log(fs.statSync(bin).size, JSON.stringify(fs.readFileSync(bin, "utf8")));
fs.unlinkSync(bin);

const st = fs.statSync(join(base, "f.txt"));
console.log(st.isFile(), st.isDirectory(), st.isSymbolicLink(), st.size);

fs.copyFileSync(join(base, "f.txt"), join(base, "g.txt"));
fs.renameSync(join(base, "g.txt"), join(base, "h.txt"));

// `copyFileSync`'s third argument. `EXCL` refuses a destination that is there,
// and the two `FICLONE` bits ask the filesystem for a reflink: the plain one
// falls back to a copy where there is none, so it succeeds everywhere.
try {
  fs.copyFileSync(join(base, "f.txt"), join(base, "h.txt"),
                  fs.constants.COPYFILE_EXCL);
} catch (e) {
  console.log((e as Error).message.replaceAll(base, "<dir>"));
}
fs.copyFileSync(join(base, "f.txt"), join(base, "clone.txt"),
                fs.constants.COPYFILE_FICLONE);
console.log(JSON.stringify(fs.readFileSync(join(base, "clone.txt"), "utf8")));
// Every failure of it names `copyfile`, whichever syscall inside it failed:
// one operation to a caller is one name in the message.
try {
  fs.copyFileSync(join(base, "missing"), join(base, "z.txt"));
} catch (e) {
  console.log((e as Error).message.replaceAll(base, "<dir>"));
}
// And a copy keeps the source's mode rather than taking a default.
fs.chmodSync(join(base, "f.txt"), 0o751);
fs.copyFileSync(join(base, "f.txt"), join(base, "moded.txt"));
console.log((fs.statSync(join(base, "moded.txt")).mode & 0o777).toString(8));
fs.chmodSync(join(base, "f.txt"), 0o644);
// Node's order, which is `scandir`'s and not the directory's.
console.log(fs.readdirSync(base).join(","));

// `{ recursive: true }`, which node walks breadth first: the whole of one
// level in sorted order, then the next, each name carrying the path it was
// found under. Depth first answers the same set in a different order.
fs.mkdirSync(join(base, "w/x/y"), { recursive: true });
fs.writeFileSync(join(base, "w/one.txt"), "");
fs.writeFileSync(join(base, "w/x/two.txt"), "");
fs.writeFileSync(join(base, "w/x/y/three.txt"), "");
console.log(fs.readdirSync(join(base, "w"), { recursive: true }).join(","));
console.log(fs.readdirSync(join(base, "w/x/y"), { recursive: true }).join(","));

// `cpSync` with `recursive`, which is a whole tree rather than one file: the
// modes come across, a symbolic link is remade as a link rather than followed,
// and the walk is breadth first. That last one is observable through
// `errorOnExist`, which reports the first destination it meets.
fs.mkdirSync(join(base, "tree/a/b"), { recursive: true });
fs.writeFileSync(join(base, "tree/one.txt"), "1");
fs.writeFileSync(join(base, "tree/a/two.txt"), "2");
fs.writeFileSync(join(base, "tree/a/b/three.txt"), "3");
fs.symlinkSync(join(base, "tree/one.txt"), join(base, "tree/link"));
fs.chmodSync(join(base, "tree/one.txt"), 0o751);
fs.cpSync(join(base, "tree"), join(base, "copy"), { recursive: true });
console.log(fs.readdirSync(join(base, "copy"), { recursive: true }).sort().join(","));
console.log((fs.statSync(join(base, "copy/one.txt")).mode & 0o777).toString(8));
console.log(fs.lstatSync(join(base, "copy/link")).isSymbolicLink());
console.log(JSON.stringify(fs.readFileSync(join(base, "copy/a/b/three.txt"), "utf8")));
// Without it, node's own error rather than the syscall's.
try {
  fs.cpSync(join(base, "tree"), join(base, "copy2"));
} catch (e) {
  console.log((e as Error).message.replaceAll(base, "<dir>"));
}
// And `errorOnExist`, which a symbolic link is not subject to: node replaces
// one whatever the flags say.
try {
  fs.cpSync(join(base, "tree"), join(base, "copy"),
            { recursive: true, errorOnExist: true, force: false });
} catch (e) {
  console.log((e as Error).message.replaceAll(base, "<dir>"));
}
// A file already there is kept without `force`, and refused with
// `errorOnExist` by the check node makes before it copies anything.
fs.writeFileSync(join(base, "kept.txt"), "old");
fs.cpSync(join(base, "tree/one.txt"), join(base, "kept.txt"), { force: false });
console.log(fs.readFileSync(join(base, "kept.txt"), "utf8"));
try {
  fs.cpSync(join(base, "tree/one.txt"), join(base, "kept.txt"), { force: false, errorOnExist: true });
} catch (e) {
  console.log((e as Error).message.replaceAll(base, "<dir>"));
}
// An option this does not read is a compile error naming it, not one dropped.

// `{ withFileTypes: true }`, which answers a `Dirent` each rather than a name.
// The kind comes back with the entry, so asking one costs nothing beyond the
// name; a `Stats` for each would be a syscall per entry.
const kind = (e: Dirent): string =>
  e.isDirectory() ? "d" : e.isSymbolicLink() ? "l" : e.isFile() ? "f" : "?";
const typed = fs.readdirSync(join(base, "w"), { withFileTypes: true });
console.log(typed.map((e) => `${e.name}:${kind(e)}`).join(","));
console.log(typed.every((e) => e.parentPath === join(base, "w")));
// Both together: the name stays bare and the directory it was found in goes on
// `parentPath`, which under a walk is that directory and not the root.
const both = fs.readdirSync(join(base, "w"), { withFileTypes: true, recursive: true });
console.log(both.map((e) => e.name).join(","));
console.log(both.map((e) => e.parentPath.replaceAll(base, "<dir>")).join(","));
console.log(both.filter((e) => e.isFIFO() || e.isSocket()
                        || e.isBlockDevice() || e.isCharacterDevice()).length);

// `statSync` asked as a question rather than as an answer. Only a missing
// path answers nothing; everything else still throws.
const here = fs.statSync(join(base, "f.txt"), { throwIfNoEntry: false });
console.log(here === undefined ? "undefined" : here.isFile());
console.log(fs.statSync(join(base, "gone"), { throwIfNoEntry: false }) === undefined);
console.log(fs.lstatSync(join(base, "gone"), { throwIfNoEntry: false }) === undefined);

fs.symlinkSync(join(base, "f.txt"), join(base, "link"));
console.log(fs.readlinkSync(join(base, "link")) === join(base, "f.txt"));
console.log(fs.lstatSync(join(base, "link")).isSymbolicLink());
console.log(fs.statSync(join(base, "link")).isFile());
console.log(fs.realpathSync(join(base, "link")).endsWith("f.txt"));

fs.chmodSync(join(base, "f.txt"), 0o600);
console.log((fs.statSync(join(base, "f.txt")).mode & 0o777).toString(8));

// The mode arguments node takes and this used to drop: on a directory, on a
// descriptor, and on the three descriptor calls that had only a path form.
fs.mkdirSync(join(base, "moded"), { mode: 0o700 });
console.log((fs.statSync(join(base, "moded")).mode & 0o777).toString(8));
const mfd = fs.openSync(join(base, "moded.bin"), "w", 0o640);
fs.closeSync(mfd);
console.log((fs.statSync(join(base, "moded.bin")).mode & 0o777).toString(8));
const dfd = fs.openSync(join(base, "moded.bin"), "r+");
fs.fchmodSync(dfd, 0o604);
fs.futimesSync(dfd, 5000, 6000);
const dst = fs.fstatSync(dfd);
console.log((dst.mode & 0o777).toString(8), dst.mtimeMs, dst.atimeMs);
// The four instants, which are the `*Ms` fields rounded to the millisecond and
// wrapped. `futimesSync` above set two of them, so those two are a fixed
// string; the other two are whenever this ran and are pinned against their own
// number instead.
console.log(dst.mtime.toISOString(), dst.atime.toISOString());
console.log(
  dst.ctime.getTime() === Math.round(dst.ctimeMs),
  dst.birthtime.getTime() === Math.round(dst.birthtimeMs),
);
fs.fchownSync(dfd, dst.uid, dst.gid);
fs.closeSync(dfd);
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

// `globSync`, which is node's own walk and minimatch under it. The order is
// that walk's, and `tests/conformance/fs_glob.ts` is where a tree with more
// than one directory at a level holds it.
fs.mkdirSync(join(base, "g/a/b"), { recursive: true });
fs.writeFileSync(join(base, "g/one.txt"), "");
fs.writeFileSync(join(base, "g/two.md"), "");
fs.writeFileSync(join(base, "g/a/three.txt"), "");
fs.writeFileSync(join(base, "g/a/b/four.txt"), "");
fs.writeFileSync(join(base, "g/.hidden"), "");
const g = (p: string): string => JSON.stringify(fs.globSync(p, { cwd: join(base, "g") }));
console.log(g("*.txt"));
console.log(g("**/*.txt"));
console.log(g("a/*"));
console.log(g("?ne.txt"));
console.log(JSON.stringify(fs.globSync("*.{txt,md}", { cwd: join(base, "g") }).sort()));
console.log(JSON.stringify(fs.globSync("[ot]*", { cwd: join(base, "g") }).sort()));
// A wildcard never matches a leading dot; a written one does.
console.log(g("*"));
console.log(JSON.stringify(fs.globSync(".*", { cwd: join(base, "g") }).sort()));
// `**` names the directory the walk started in, because it may consume
// nothing. A trailing slash asks for directories alone.
console.log(JSON.stringify(fs.globSync("**", { cwd: join(base, "g") }).sort()));
console.log(JSON.stringify(fs.globSync("**/", { cwd: join(base, "g") }).sort()));
console.log(JSON.stringify(fs.globSync("a/**", { cwd: join(base, "g") }).sort()));
console.log(g("nothing/*"));
// And with the types, which is the same walk answering `Dirent`s.
console.log(fs.globSync("**/*.txt", { cwd: join(base, "g"), withFileTypes: true })
  .map((e) => e.name).join(","));

// One descriptor's bytes into and out of several buffers in one syscall.
// `position` is where in the file rather than where in the buffers, and `-1`
// is node's `null`: wherever the descriptor happens to be.
const vfd = fs.openSync(join(base, "v.bin"), "w+");
console.log(fs.writevSync(vfd, [new Uint8Array([104, 105]), new Uint8Array([33])]));
console.log(fs.writevSync(vfd, [new Uint8Array([63])], 0));
const va = new Uint8Array(2);
const vb = new Uint8Array(1);
console.log(fs.readvSync(vfd, [va, vb], 0), [...va].join(","), [...vb].join(","));
fs.closeSync(vfd);

// What filesystem a path is on. The numbers are the machine's, so what is
// checked is the shape and that they are not nonsense.
const vfs = fs.statfsSync(base);
console.log(JSON.stringify(Object.keys(vfs)));
console.log(vfs.bsize > 0 && vfs.blocks > 0 && vfs.bavail <= vfs.bfree);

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
// `opendirSync`, which is a directory read one entry at a time rather than all
// at once. `readdirSync` builds the whole list; this is the other shape, and
// the handle closes its directory when the last reference to it goes.
fs.mkdirSync(join(base, "opened"));
fs.writeFileSync(join(base, "opened", "one.txt"), "1");
fs.writeFileSync(join(base, "opened", "two.txt"), "2");
fs.mkdirSync(join(base, "opened", "inner"));
const opened = fs.opendirSync(join(base, "opened"));
console.log(opened.path === join(base, "opened"));
const walked: string[] = [];
let entry = opened.readSync();
while (entry !== null) {
  walked.push(entry.name + (entry.isDirectory() ? "/" : ""));
  entry = opened.readSync();
}
console.log(walked.sort().join(","));
// `null` at the end rather than `undefined`, and reading a handle that was
// closed is node's own error rather than the syscall's.
console.log(opened.readSync() === null);
opened.closeSync();
try {
  opened.readSync();
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
// The one `fs` failure node reports without the path, which its promise half
// reports with: both were read off the engine.
try {
  fs.opendirSync(join(base, "no-such-directory"));
} catch (e) {
  console.log((e as Error).message);
}

fs.rmSync(base, { recursive: true, force: true });
console.log(fs.existsSync(base));
