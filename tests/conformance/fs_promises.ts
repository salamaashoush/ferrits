// engine-lacks: wasi `statfs`, there being no filesystem statistics in preview 1
// bun-diverges: bun names a different syscall in two of these messages, and
// node is the reference. `realpath` of a missing path reports `lstat` there
// and `realpath` here, and `truncate` reports `truncate` there and `open`
// here, which is what node prints because node opens the path first.
// `node:fs/promises`, and the threadpool underneath it.
//
// POSIX has no portable asynchronous file read, so a `readFile` that answers a
// promise means a blocking read on another thread and a way to get the answer
// back. That way is the poller's wake: the pool thread posts the completion to
// the loop that asked and wakes it, and the loop builds the string and settles
// the promise on its own thread.
//
// Nothing the pool thread touches is counted. The bump allocator is a single
// unlocked global, so a string built off the loop thread would be a race that
// `--rc-check` cannot see; the bytes cross as plain memory and become a string
// only once they are back. Every call below is that same shape, which is why
// each is one line of `crates/ferrits/src/api/fs_promises.rs` and no code in the compiler.
//
// The message a rejection carries is node's, and node's is libuv's error table
// rather than `strerror`'s: `EEXIST` is "file already exists" in one and "File
// exists" in the other. A program that prints `e.message` prints these, so
// they are part of the contract and every one of them is checked here.
//
// Everything is written under a directory this makes and removes, so the test
// carries its own input and leaves nothing behind.
import { existsSync } from "node:fs";
import {
  access,
  appendFile,
  chmod,
  copyFile,
  cp,
  link,
  lstat,
  mkdir,
  opendir,
  mkdtemp,
  open,
  readdir,
  readFile,
  readlink,
  realpath,
  rename,
  rm,
  rmdir,
  stat,
  statfs,
  symlink,
  truncate,
  unlink,
  utimes,
  writeFile,
} from "node:fs/promises";

// Made here rather than by the sync half, so that a directory left behind by
// an interrupted run fails the same way under every engine: `mkdir` without
// `recursive` reports EEXIST, and `mkdirSync` swallows it.
const dir = "./fs-promises-conformance";
await mkdir(dir);

// What a failure prints, which is the half that is easy to get subtly wrong.
async function fails(what: string, run: () => Promise<void>): Promise<void> {
  try {
    await run();
    console.log(what, "-> unreachable");
  } catch (e) {
    console.log(what, "!!", e instanceof Error ? e.message : "?");
  }
}

// -------------------------------------------------------------- the happy path

await writeFile(dir + "/one.txt", "one\ntwo\nthree\n");
const text = await readFile(dir + "/one.txt", "utf8");
console.log("length:", text.length);
console.log("lines:", text.trim().split("\n").length);
console.log("first:", text.split("\n")[0]);

// A write truncates and an append does not, which is the one flag between them.
await writeFile(dir + "/two.txt", "abc");
await appendFile(dir + "/two.txt", "def");
await writeFile(dir + "/three.txt", "xyz");
await writeFile(dir + "/three.txt", "z");
console.log("append:", await readFile(dir + "/two.txt", "utf8"));
console.log("truncate:", await readFile(dir + "/three.txt", "utf8"));

await copyFile(dir + "/two.txt", dir + "/copy.txt");
await rename(dir + "/copy.txt", dir + "/moved.txt");
console.log("copied and moved:", await readFile(dir + "/moved.txt", "utf8"));

await mkdir(dir + "/nested");
await writeFile(dir + "/nested/inner.txt", "in");
console.log("nested:", await readFile(dir + "/nested/inner.txt", "utf8"));

// The options the promise half took none of, where the sync half took all
// three: every missing parent, a mode, and a walk that answers what each name
// is rather than only what it is called.
await mkdir(dir + "/deep/a/b", { recursive: true, mode: 0o750 });
console.log("recursive mkdir:", (await stat(dir + "/deep/a/b")).isDirectory());
await writeFile(dir + "/deep/one.txt", "1");
await writeFile(dir + "/deep/a/two.txt", "2");
console.log("walk:", (await readdir(dir + "/deep", { recursive: true })).join(","));
const kinds = await readdir(dir + "/deep", { withFileTypes: true });
console.log("kinds:", kinds.map((e) => `${e.name}:${e.isDirectory() ? "d" : "f"}`).join(","));
console.log("parent:", kinds.every((e) => e.parentPath === dir + "/deep"));
// And `rm` with the two flags, which is what deletes the tree just made.
await rm(dir + "/deep", { recursive: true });
console.log("gone:", (await readdir(dir)).includes("deep"));
await rm(dir + "/never-was", { force: true });
console.log("force on a missing path is not an error");

// `cp` with the same three flags as the sync half, and node's own wording for
// each refusal: the two halves of `cp` word theirs differently and the
// contract is node's rather than consistency.
await mkdir(dir + "/tree/a", { recursive: true });
await writeFile(dir + "/tree/one.txt", "1");
await writeFile(dir + "/tree/a/two.txt", "2");
await symlink(dir + "/tree/one.txt", dir + "/tree/link");
await cp(dir + "/tree", dir + "/copy", { recursive: true });
console.log("cp walk:", (await readdir(dir + "/copy", { recursive: true })).sort().join(","));
console.log("cp link:", (await lstat(dir + "/copy/link")).isSymbolicLink());
await fails("cp a directory without recursive", async () => {
  await cp(dir + "/tree", dir + "/copy2");
});
await fails("cp onto something that exists", async () => {
  await cp(dir + "/tree", dir + "/copy", { recursive: true, errorOnExist: true, force: false });
});
await rm(dir + "/tree", { recursive: true });
await rm(dir + "/copy", { recursive: true });

// The bytes, which is what node answers where nothing said how to read them,
// and what it takes where a program has bytes rather than text.
await writeFile(dir + "/bin", new Uint8Array([0, 64, 200, 255]));
const raw = await readFile(dir + "/bin");
console.log("bytes:", raw.length, raw[0], raw[2], raw instanceof Uint8Array);
await appendFile(dir + "/bin", new Uint8Array([1]));
console.log("appended bytes:", (await readFile(dir + "/bin")).length);
await writeFile(dir + "/bin", "hé");
console.log("hex:", await readFile(dir + "/bin", "hex"));
console.log("opts:", await readFile(dir + "/bin", { encoding: "utf8" }));
await writeFile(dir + "/bin", "4869", "hex");
console.log("from hex:", await readFile(dir + "/bin", "utf8"));
await rm(dir + "/bin");

// Node reads a directory through `scandir`, which sorts the names, and bun
// hands back the order the filesystem kept them in. Sorting here is what makes
// the line the same under all three rather than the same under two.
const names = await readdir(dir);
console.log("readdir:", names.sort().join(","));
console.log("readdir nested:", (await readdir(dir + "/nested")).sort().join(","));

// `access` answers nothing and rejects when it cannot reach the path, so its
// whole result is which of those happened.
await access(dir + "/one.txt");
console.log("access:", true);

// Several at once, which is the whole point of the pool.
const many = await Promise.all([
  readFile(dir + "/one.txt", "utf8"),
  readFile(dir + "/two.txt", "utf8"),
  readFile(dir + "/three.txt", "utf8"),
]);
let total = 0;
for (let i = 0; i < many.length; i++) total += (many[i] ?? "").length;
console.log("three reads:", total);

// ---------------------------------------------------------------- the failures

const gone = dir + "/definitely-not-here.txt";

await fails("readFile missing", async () => {
  await readFile(gone, "utf8");
});
// A directory opens and then refuses to be read. Node named that one without
// a path until 26 and names it now, which is the one message that moved
// between the two and the reason `mise.toml` pins which node the gate means.
await fails("readFile directory", async () => {
  await readFile(dir + "/nested", "utf8");
});
await fails("writeFile no parent", async () => {
  await writeFile(dir + "/no/such/x.txt", "x");
});
await fails("appendFile no parent", async () => {
  await appendFile(dir + "/no/such/x.txt", "x");
});
await fails("unlink missing", async () => {
  await unlink(gone);
});
await fails("rmdir missing", async () => {
  await rmdir(dir + "/no-such-dir");
});
await fails("rmdir a file", async () => {
  await rmdir(dir + "/one.txt");
});
// Without `recursive` a directory that is already there is an error rather
// than a no-op, which is where this differs from `mkdirSync`.
await fails("mkdir existing", async () => {
  await mkdir(dir + "/nested");
});
await fails("mkdir no parent", async () => {
  await mkdir(dir + "/no/such/deep");
});
await fails("readdir missing", async () => {
  await readdir(dir + "/no-such-dir");
});
await fails("readdir a file", async () => {
  await readdir(dir + "/one.txt");
});
await fails("copyFile missing", async () => {
  await copyFile(gone, dir + "/out.txt");
});
await fails("rename missing", async () => {
  await rename(gone, dir + "/out.txt");
});
await fails("access missing", async () => {
  await access(gone);
});
// `rm` stats before it unlinks, so a missing path is reported against `lstat`
// and a directory is refused with an error of node's own.
await fails("rm missing", async () => {
  await rm(gone);
});
await fails("rm a directory", async () => {
  await rm(dir + "/nested");
});

// A rejection is an ordinary Error, so `instanceof` answers on it.
try {
  await readFile(gone, "utf8");
  console.log("unreachable");
} catch (e) {
  console.log("rejected:", e instanceof Error);
}

// -------------------------------------------------------------- the metadata

// Everything printed here has to be the same on every machine as well as
// every engine, so the times and the mode are set first and the numbers that
// describe the filesystem rather than the file are left alone: `dev`, `ino`,
// `blksize`, `blocks` and the owner are the machine's, and `birthtimeMs` is
// not a thing Linux keeps in a `stat` at all.
await chmod(dir + "/one.txt", 0o644);
await utimes(dir + "/one.txt", 1000, 2000);

const info = await stat(dir + "/one.txt");
console.log("stat size:", info.size, "links:", info.nlink);
console.log("stat mode:", info.mode.toString(8));
console.log("stat times:", info.atimeMs, info.mtimeMs);
console.log("stat kind:", info.isFile(), info.isDirectory(), info.isSymbolicLink());
console.log("stat dir:", (await stat(dir + "/nested")).isDirectory());

// A hard link is the same file under another name, which is what `nlink` says.
await link(dir + "/one.txt", dir + "/hard.txt");
console.log("hard link:", (await stat(dir + "/one.txt")).nlink);
await unlink(dir + "/hard.txt");

// `lstat` is the same call that does not follow the link, which is the whole
// difference between them and the only way to see a symlink at all.
await symlink("one.txt", dir + "/pointer");
const linked = await lstat(dir + "/pointer");
console.log("lstat link:", linked.isSymbolicLink(), linked.isFile());
console.log("stat through link:", (await stat(dir + "/pointer")).isFile());
console.log("readlink:", await readlink(dir + "/pointer"));
await unlink(dir + "/pointer");

// `realpath` answers an absolute path, so only its tail can be printed.
console.log("realpath:", (await realpath(dir + "/one.txt")).endsWith("one.txt"));

await truncate(dir + "/two.txt", 2);
console.log("truncated:", await readFile(dir + "/two.txt", "utf8"));

// `cp` is `copyFile` that refuses a directory the way node refuses it.
await cp(dir + "/one.txt", dir + "/copied.txt");
console.log("cp:", (await readFile(dir + "/copied.txt", "utf8")).length);
await rm(dir + "/copied.txt");

// The name is random, so only its shape can be printed.
const temp = await mkdtemp(dir + "/tmp-");
console.log("mkdtemp:", temp.startsWith(dir + "/tmp-"), temp.length - dir.length);
await rmdir(temp);

// --------------------------------------------------------------- a handle
//
// The same operations against an open descriptor rather than a path. The
// descriptor number is the machine's, so only whether there is one is printed.
const handle = await open(dir + "/handle.txt", "w");
console.log("open:", handle.fd >= 0);
await handle.writeFile("first");
await handle.appendFile("-second");
await handle.sync();
console.log("handle wrote:", await readFile(dir + "/handle.txt", "utf8"));
console.log("handle stat:", (await handle.stat()).size, (await handle.stat()).isFile());
await handle.truncate(5);
await handle.chmod(0o600);
await handle.utimes(3000, 4000);
await handle.close();
// Closing twice is not an error, and the second one settles the same way.
await handle.close();
console.log("handle truncated:", await readFile(dir + "/handle.txt", "utf8"));
const after = await stat(dir + "/handle.txt");
console.log("handle mode:", after.mode.toString(8), after.mtimeMs);

const reader = await open(dir + "/handle.txt", "r");
console.log("handle read:", await reader.readFile("utf8"));
await reader.close();
// The same three answers from a descriptor: a `Buffer` where no encoding was
// asked for, and any of node's spellings where one was.
const rawReader = await open(dir + "/handle.txt", "r");
const handleBytes = await rawReader.readFile();
console.log("handle bytes:", handleBytes.length, handleBytes[0]);
await rawReader.close();
const hexReader = await open(dir + "/handle.txt", "r");
console.log("handle hex:", await hexReader.readFile("hex"));
await hexReader.close();
const binWriter = await open(dir + "/handle.bin", "w");
await binWriter.writeFile(new Uint8Array([5, 6, 7]));
await binWriter.close();
console.log("handle wrote bytes:", (await readFile(dir + "/handle.bin")).length);
await rm(dir + "/handle.bin");
await rm(dir + "/handle.txt");

// The positioned four. Each answers the count and the buffer the bytes went
// into or came out of, and the buffer is the caller's own object rather than a
// copy, which is what `=== written` below is asking.
const posPath = dir + "/positioned.bin";
const posW = await open(posPath, "w");
const written = Buffer.from("abcdefgh");
const put = await posW.write(written, 0, 8, 0);
console.log("wrote:", put.bytesWritten, put.buffer === written);
const putv = await posW.writev([Buffer.from("ij"), Buffer.from("kl")], 8);
console.log("wrotev:", putv.bytesWritten, putv.buffers.length);
// A string is written whole at a position, which is node's other argument
// order, and the record holds the string it wrote.
const puts = await posW.write("mno");
console.log("wrote text:", puts.bytesWritten, puts.buffer);
await posW.close();

const posR = await open(posPath, "r");
const into = Buffer.alloc(8);
const got = await posR.read(into, 0, 8, 0);
console.log("read:", got.bytesRead, got.buffer === into, got.buffer.toString("utf8"));
// The length defaults to what is left of the buffer past the offset, and the
// position to wherever the descriptor is.
const half = Buffer.alloc(4);
console.log("read default:", (await posR.read(half)).bytesRead, half.toString("utf8"));
const parts = [Buffer.alloc(2), Buffer.alloc(2)];
const gotv = await posR.readv(parts, 8);
console.log(
  "readv:",
  gotv.bytesRead,
  gotv.buffers.length,
  parts[0]!.toString("utf8"),
  parts[1]!.toString("utf8"),
);
// A range outside the buffer is node's own `ERR_OUT_OF_RANGE`, in its words,
// and the synchronous pair says the same thing because it is the same check.
try {
  await posR.read(Buffer.alloc(2), 0, 9, 0);
} catch (e) {
  console.log("range:", (e as Error).name, (e as Error).message);
}
await posR.close();
await rm(posPath);

// `opendir`, the same handle on a pool thread. `for await` is what it exists
// to be read with, and node's own documentation opens with that loop.
const openedDir = dir + "/opened";
await mkdir(openedDir);
await writeFile(openedDir + "/one.txt", "1");
await writeFile(openedDir + "/two.txt", "2");
await mkdir(openedDir + "/inner");
const dirHandle = await opendir(openedDir);
console.log("dir path:", dirHandle.path === openedDir);
const entries: string[] = [];
let each = await dirHandle.read();
while (each !== null) {
  entries.push(each.name + (each.isDirectory() ? "/" : ""));
  each = await dirHandle.read();
}
console.log("dir entries:", entries.sort().join(","));
await dirHandle.close();

const looped = await opendir(openedDir);
const seen: string[] = [];
for await (const one of looped) seen.push(one.name);
console.log("dir loop:", seen.sort().join(","));

// Reading a handle that was closed is node's own error rather than the
// syscall's, and a directory that is not there carries the path here where the
// synchronous half reports without it.
const closedDir = await opendir(openedDir);
await closedDir.close();
try {
  await closedDir.read();
} catch (e) {
  console.log("dir closed:", (e as Error).message);
}
try {
  await opendir(dir + "/no-such-directory");
} catch (e) {
  console.log("dir missing:", (e as Error).message);
}
// Reads issued without awaiting the one before them. Node serialises them on
// the handle and hands the entries out in call order; two pool threads on one
// directory stream would answer the same set in whichever order they finished,
// so a second read waits for the first rather than racing it.
const raced = await opendir(openedDir);
const first = raced.read();
const second = raced.read();
const third = raced.read();
const inOrder: string[] = [];
for (const pending of [first, second, third]) {
  const one = await pending;
  inOrder.push(one === null ? "-" : one.name);
}
console.log("dir in order:", inOrder.sort().join(","), inOrder.length);
await raced.close();

await rm(openedDir, { recursive: true });

// The same eight numbers, promised.
const vfs = await statfs(dir);
console.log("statfs:", JSON.stringify(Object.keys(vfs)));
console.log("statfs plausible:", vfs.bsize > 0 && vfs.blocks > 0);
await fails("statfs missing", async () => {
  await statfs(gone);
});

await fails("stat missing", async () => {
  await stat(gone);
});
await fails("lstat missing", async () => {
  await lstat(gone);
});
await fails("open missing", async () => {
  await open(gone, "r");
});
await fails("readlink not a link", async () => {
  await readlink(dir + "/one.txt");
});
await fails("realpath missing", async () => {
  await realpath(gone);
});
await fails("chmod missing", async () => {
  await chmod(gone, 0o644);
});
await fails("link missing", async () => {
  await link(gone, dir + "/x");
});
await fails("symlink onto itself", async () => {
  await symlink(dir + "/one.txt", dir + "/one.txt");
});
// Node opens the path and truncates the descriptor, so this is reported
// against `open` rather than against `truncate`.
await fails("truncate missing", async () => {
  await truncate(gone, 0);
});
await fails("utimes missing", async () => {
  await utimes(gone, 1, 2);
});
await fails("cp missing", async () => {
  await cp(gone, dir + "/x");
});
await fails("cp a directory", async () => {
  await cp(dir + "/nested", dir + "/copy-of-nested");
});

// ------------------------------------------------------------------ cleaning up

await unlink(dir + "/nested/inner.txt");
await rmdir(dir + "/nested");
await rm(dir + "/one.txt");
await rm(dir + "/two.txt");
await rm(dir + "/three.txt");
await rm(dir + "/moved.txt");
console.log("emptied:", (await readdir(dir)).length);
await rmdir(dir);
console.log("cleaned up:", !existsSync(dir));
