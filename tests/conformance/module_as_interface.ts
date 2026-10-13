// engine-lacks: wasi file modes, which a `stat` there answers without permission bits
// One of node's modules where an interface is wanted. A program writes one
// body against the five calls it makes and hands it `node:fs/promises`, or
// an object of its own making the same calls another way, and the body does
// not know which it was given.
//
// A namespace holds no state, so the module behind the interface is each
// method answered by the function of that name, called with the method's own
// parameters. The options among them arrive typed as the interface types
// them: `recursive: true` is a constant where the call is compiled, `mode` is
// read as the program runs, and `flag` is there or it is not.
//
// Each runs in a directory of its own beside the program, which it makes and
// removes, and removes first in case a run before it did not get that far.
// Nothing printed is a time the clock chose: the one time read back is one
// `utimes` set.
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";

interface Io {
  mkdir(path: string, options?: { recursive: true }): Promise<unknown>;
  rename(from: string, to: string): Promise<void>;
  rm(path: string, options: { force: true }): Promise<void>;
  utimes(path: string, atime: Date, mtime: Date): Promise<void>;
  writeFile(file: string, data: Uint8Array, options: { mode: number; flag?: "wx" }): Promise<void>;
}

// The same five, blocking, behind the async signatures.
function blocking(): Io {
  return {
    mkdir: async (path, options) => fs.mkdirSync(path, options),
    rename: async (from, to) => fs.renameSync(from, to),
    rm: async (path, options) => fs.rmSync(path, options),
    utimes: async (path, atime, mtime) => fs.utimesSync(path, atime, mtime),
    writeFile: async (file, data, options) => fs.writeFileSync(file, data, options),
  };
}

const pooled: Io = fsp;

async function exercise(label: string, io: Io, root: string): Promise<void> {
  fs.rmSync(root, { recursive: true, force: true });
  const dir = path.join(root, "a", "b");
  // Under `recursive` node answers the first directory it had to make, and
  // nothing where every one was already there.
  const made = await io.mkdir(dir, { recursive: true });
  console.log(label, "made", typeof made === "string" ? path.basename(made) : made);
  console.log(label, "again", await io.mkdir(dir, { recursive: true }));

  const file = path.join(dir, "blob");
  const bytes = new TextEncoder().encode("content");
  await io.writeFile(file, bytes, { mode: 0o640, flag: "wx" });
  console.log(label, "wrote", fs.readFileSync(file, "utf8"), (fs.statSync(file).mode & 0o777).toString(8));
  // `wx` refuses a file that is already there.
  try {
    await io.writeFile(file, bytes, { mode: 0o640, flag: "wx" });
    console.log(label, "no error");
  } catch (error) {
    console.log(label, "refused", (error as NodeJS.ErrnoException).code);
  }

  // Without the flag the write replaces, and the rename is over the first.
  const temp = `${file}.tmp`;
  await io.writeFile(temp, new TextEncoder().encode("replaced"), { mode: 0o600 });
  await io.rename(temp, file);
  console.log(label, "renamed", fs.readFileSync(file, "utf8"), fs.existsSync(temp));

  const then = new Date(86_400_000);
  await io.utimes(file, then, then);
  console.log(label, "touched", fs.statSync(file).mtimeMs);

  // `force` makes a path that is not there nothing to report.
  await io.rm(file, { force: true });
  await io.rm(file, { force: true });
  console.log(label, "removed", fs.existsSync(file));

  // Read off the interface rather than called through it, each is the
  // function it was.
  const { rename, writeFile } = io;
  await writeFile(temp, bytes, { mode: 0o644 });
  await rename(temp, file);
  console.log(label, "by value", fs.readFileSync(file, "utf8"));

  // A missing parent is the module's own error either way.
  try {
    await io.mkdir(path.join(root, "x", "y"));
    console.log(label, "no error");
  } catch (error) {
    console.log(label, "flat", (error as NodeJS.ErrnoException).code);
  }
  fs.rmSync(root, { recursive: true, force: true });
}

await exercise("module", pooled, "./module-as-interface-module");
await exercise("object", blocking(), "./module-as-interface-object");
// Which of the two is decided as the program runs, and the body is one.
const chosen: Io = process.argv.length > 9 ? blocking() : pooled;
await exercise("chosen", chosen, "./module-as-interface-chosen");

// An option that decides what a member answers, typed as the literal it is
// by the interface: an encoding alone and in an options object, which make a
// read a string, and `withFileTypes`, which makes a listing `Dirent`s.
interface Reads {
  readFileSync(path: string, encoding: "utf8"): string;
  readdirSync(path: string, options: { withFileTypes: true }): fs.Dirent[];
  existsSync(path: string): boolean;
}
interface ReadsLater {
  readFile(path: string, options: { encoding: "hex" }): Promise<string>;
  readdir(path: string): Promise<string[]>;
}
const reads: Reads = fs;
const later: ReadsLater = fsp;
const scratch = "./module-as-interface-reads";
fs.rmSync(scratch, { recursive: true, force: true });
fs.mkdirSync(scratch);
fs.writeFileSync(path.join(scratch, "note"), "ok");
console.log(reads.readFileSync(path.join(scratch, "note"), "utf8"), reads.existsSync(scratch));
console.log(reads.readdirSync(scratch, { withFileTypes: true }).map((entry) => `${entry.name}:${entry.isFile()}`).join(" "));
console.log(await later.readFile(path.join(scratch, "note"), { encoding: "hex" }), (await later.readdir(scratch)).join(" "));
fs.rmSync(scratch, { recursive: true, force: true });

// Another module, and methods that take nothing.
interface Host {
  platform(): string;
  homedir(): string;
  tmpdir(): string;
}
const host: Host = os;
console.log(host.platform() === os.platform(), host.homedir() === os.homedir(), host.tmpdir() === os.tmpdir());
