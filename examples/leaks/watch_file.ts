// A stat watcher started and stopped every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/watch_file.ts -o /tmp/t
//   /tmp/t 2000 && /tmp/t 4000
//
// `live=` on the last line has to be the same at both sizes. Three things are
// counted here and each is let go somewhere else: the watcher itself, the
// repeating timer's reference to it, and the `Stats` its last poll took. The
// timer's is the one that is easy to lose, being given back at the cancel
// rather than where the program stops holding the handle.
import { mkdtempSync, rmSync, unwatchFile, watchFile, writeFileSync } from "node:fs";
import type { Stats } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const N = Number(process.argv[2] ?? "2000");
const base = mkdtempSync(join(tmpdir(), "tsllvm-watch-leak-"));
const file = join(base, "a.txt");
writeFileSync(file, "one");

let seen = 0;
for (let i = 0; i < N; i++) {
  // Stopped through the handle half the time and through the module the other
  // half: the two are one operation and both have to give the same references
  // back.
  const w = watchFile(file, { interval: 1000 }, (curr: Stats) => {
    seen += curr.size;
  });
  if (i % 2 === 0) w.stop();
  else unwatchFile(file);
}

// One held to the end, so the number is a constant rather than zero.
const kept = watchFile(file, { interval: 1000, persistent: false }, (curr: Stats) => {
  seen += curr.size;
});
// Referenced and then not: an unreferenced timer is what lets this program
// end while still holding a watcher that has never been stopped.
console.log(seen, kept.ref().unref() === kept);
rmSync(base, { recursive: true });
