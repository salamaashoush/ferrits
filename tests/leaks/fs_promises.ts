// A file operation handed to the threadpool every turn, settled and dropped.
//
//   ./target/release/tsllvm build --stats examples/leaks/fs_promises.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. Each turn makes a
// promise, a work item, a copy of the path, and whatever the completion builds,
// and the ones that are not counted are freed by hand in the completion. A
// rejection takes the other path, where the Error and its message are counted
// and the promise owns them until the catch does.
//
// The completions differ in what they hand over and each is here for that
// reason: a string, an array of strings, a `Stats`, a `FileHandle`, and
// nothing at all. A `Promise<void>` settles with no value, so the mistake it
// catches is the opposite one, a promise that releases a value it never held.
// A `FileHandle` catches a third: its count is what closes the descriptor, so
// one that leaks does not merely grow the process, it runs it out of
// descriptors.
import { writeFileSync, unlinkSync } from "node:fs";
import {
  appendFile,
  copyFile,
  lstat,
  mkdir,
  mkdtemp,
  open,
  readdir,
  readFile as read,
  readlink,
  realpath,
  rename,
  rm,
  rmdir,
  stat,
  symlink,
  unlink,
  writeFile,
} from "node:fs/promises";

const path = "./fs-leaks.tmp";
const dir = "./fs-leaks-dir";
writeFileSync(path, "some bytes to read back\n");

let n = 0;
const N = Number(process.argv[2] ?? "1000");

// The string completion, and the rejection beside it.
for (let i = 0; i < N; i++) {
  n += (await read(path, "utf8")).length;
  try {
    await read("./not-here.tmp", "utf8");
  } catch (e) {
    n += e instanceof Error ? 1 : 0;
  }
}
unlinkSync(path);
console.log(n);

// The array completion: `readdir` builds a counted array of counted strings on
// the loop thread, and the promise owns it until the await takes it.
await mkdir(dir);
await writeFile(dir + "/a.txt", "a");
await writeFile(dir + "/b.txt", "bb");

let names = 0;
for (let i = 0; i < N; i++) {
  const listed = await readdir(dir);
  names += listed.length;
  // Held rather than consumed in place, so the release is the binding going
  // out of scope rather than the temporary dying at the call.
  const first = listed[0];
  names += (first ?? "").length;
  try {
    await readdir(dir + "/no-such-dir");
  } catch (e) {
    names += e instanceof Error ? 1 : 0;
  }
}
console.log(names);

// The empty completion. Nothing crosses, so what this catches is a promise
// that releases a value it was never given.
let done = 0;
for (let i = 0; i < N; i++) {
  await writeFile(dir + "/c.txt", "ccc");
  await appendFile(dir + "/c.txt", "d");
  await copyFile(dir + "/c.txt", dir + "/d.txt");
  await rename(dir + "/d.txt", dir + "/e.txt");
  await unlink(dir + "/e.txt");
  await rm(dir + "/c.txt");
  try {
    await unlink(dir + "/no-such-file");
  } catch (e) {
    done += e instanceof Error ? 1 : 0;
  }
}
console.log(done);

// The two counted types `fs/promises` answers with. A `Stats` is an object of
// its own kind and a `FileHandle` holds a descriptor, so a count that does not
// come back leaks memory in the first case and descriptors in the second,
// which is the one that takes a process down rather than growing it.
let described = 0;
for (let i = 0; i < N; i++) {
  const info = await stat(dir + "/a.txt");
  described = (described + info.size + (info.isFile() ? 1 : 0)) % 251;
  // Held rather than consumed in place, so the release is the binding going
  // out of scope rather than the temporary dying at the call.
  const link = await lstat(dir + "/a.txt");
  described = (described + link.nlink) % 251;
  try {
    await stat(dir + "/no-such-file");
  } catch (e) {
    described = (described + (e instanceof Error ? 1 : 0)) % 251;
  }
}
console.log(described);

// A handle closed by hand, and one that is not: the drop has to close that
// one, or the process runs out of descriptors long before the loop ends.
let handled = 0;
for (let i = 0; i < N; i++) {
  const h = await open(dir + "/a.txt", "r");
  handled = (handled + (await h.readFile("utf8")).length) % 251;
  handled = (handled + (await h.stat()).size) % 251;
  await h.close();
  // Never closed. There is nothing here but the count.
  const forgotten = await open(dir + "/a.txt", "r");
  handled = (handled + (forgotten.fd >= 0 ? 1 : 0)) % 251;
}
console.log(handled);

// The three that answer a path, each of which builds a string in its
// completion out of bytes that crossed as plain memory.
await symlink("a.txt", dir + "/pointer");
let paths = 0;
for (let i = 0; i < N; i++) {
  paths = (paths + (await readlink(dir + "/pointer")).length) % 251;
  paths = (paths + (await realpath(dir + "/a.txt")).length) % 251;
  const t = await mkdtemp(dir + "/t-");
  paths = (paths + t.length) % 251;
  await rmdir(t);
}
console.log(paths);
await unlink(dir + "/pointer");

await rm(dir + "/a.txt");
await rm(dir + "/b.txt");
await rmdir(dir);
