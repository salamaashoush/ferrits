// `fs.watch` over a directory and over a file: libuv's reading of inotify,
// `rename` for an entry appearing, moving or going and `change` for its
// content, with `close` on the tick after `close()`. A watcher that is not
// referenced does not keep the program up.
import { type FSWatcher, appendFileSync, mkdtempSync, renameSync, rmSync, unlinkSync, watch, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const dir = mkdtempSync(join(tmpdir(), "watch-"));
const seen: string[] = [];
const w: FSWatcher = watch(dir, (type, name) => seen.push(`dir ${type} ${name}`));
w.on("close", () => console.log("closed"));
console.log(w.ref() === w, w.unref() === w, w.ref() === w);

const pause = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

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
rmSync(dir, { recursive: true });
