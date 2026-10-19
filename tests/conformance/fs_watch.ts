// `fs.watch` over a directory and over a file: libuv's reading of inotify on
// Linux and of FSEvents and kqueue on a Mac, `rename` for an entry appearing,
// moving or going and `change` for its content, with `close` on the tick
// after `close()`. A watcher that is not referenced does not keep the program
// up. The watched directory has a name of its own because FSEvents reports the
// directory itself by name, and `mkdtemp`'s is random.
import { type FSWatcher, appendFileSync, mkdirSync, mkdtempSync, renameSync, rmSync, unlinkSync, watch, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const pause = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

const root = mkdtempSync(join(tmpdir(), "watch-"));
const dir = join(root, "watched");
mkdirSync(dir);
// FSEvents can still report a change from just before a stream starts, and
// whether it does is timing; settled first, neither node nor this does.
await pause(300);
const seen: string[] = [];
const w: FSWatcher = watch(dir, (type, name) => seen.push(`dir ${type} ${name}`));
w.on("close", () => console.log("closed"));
console.log(w.ref() === w, w.unref() === w, w.ref() === w);

writeFileSync(join(dir, "a"), "x");
await pause(50);
renameSync(join(dir, "a"), join(dir, "b"));
await pause(50);
unlinkSync(join(dir, "b"));
await pause(50);
w.close();
console.log("after close");
w.close();
await pause(20);
console.log(seen.join("\n"));

writeFileSync(join(dir, "f"), "1");
const file = watch(join(dir, "f"), { persistent: true });
const fileSeen: string[] = [];
file.on("change", (type, name) => fileSeen.push(`${type} ${name}`));
appendFileSync(join(dir, "f"), "2");
await pause(50);
// Once the program has yielded, which is when libuv registers a file's
// kqueue filter: on a Mac the append above, made before then, is not seen.
appendFileSync(join(dir, "f"), "3");
await pause(50);
file.close();
console.log(fileSeen.join("\n"));

try {
  watch(join(dir, "missing"));
} catch (e) {
  console.log((e as Error).message.replace(dir, "<dir>"));
}

// An unreferenced watcher does not keep the program up.
const quiet = watch(dir, { persistent: false }, () => {});
quiet.unref();
rmSync(root, { recursive: true });
