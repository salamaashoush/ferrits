// engine-lacks: browser a file system that notifies, the one in a page being memory
// bun-diverges: bun's `StatWatcher.unref` answers `undefined` where node's and
// this one answer the watcher, so the chain on the last line throws there.
//
// `fs.watchFile`, which is a stat every interval and not a notification.
//
// Node's own is `uv_fs_poll`: it takes a stat, compares it with the last one
// and calls the listener where they differ. So a change is reported up to
// `interval` late, both arguments are a `Stats` whatever happened, and a path
// that is not there stats as zeroes rather than as an error. That last one is
// what makes a file appearing an event of its own.
import {
  appendFileSync,
  mkdtempSync,
  rmSync,
  unlinkSync,
  unwatchFile,
  watchFile,
  writeFileSync,
} from "node:fs";
import type { Stats } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = mkdtempSync(join(tmpdir(), "ferrits-watch-"));
const INTERVAL = 25;

// One watcher with its events queued, so a step waits for the next event
// rather than for the clock.
//
// One rather than one per step, because node takes the first stat on a pool
// thread: a watch registered and written to in the same turn can have the
// write land ahead of that stat, and a watcher registered where one for the
// same path is still stopping sees the stat the last one left. Both are races
// a fresh watcher per step loses at random, and neither is this project's:
// node's own output differed between two runs of the same program.
function watched(path: string): [() => Promise<string>, () => void] {
  const queue: string[] = [];
  let wake: (() => void) | null = null;
  const on = (curr: Stats, prev: Stats) => {
    queue.push(`${prev.size} -> ${curr.size}`);
    const w = wake;
    wake = null;
    if (w) w();
  };
  watchFile(path, { interval: INTERVAL }, on);
  const next = (): Promise<string> => {
    const held = queue.shift();
    if (held !== undefined) return Promise.resolve(held);
    return new Promise<string>((done) => {
      wake = () => done(queue.shift() ?? "");
    });
  };
  return [next, () => unwatchFile(path, on)];
}

// The first stat, which nothing observes where the file is already there.
function settled(): Promise<void> {
  return new Promise<void>((done) => {
    setTimeout(done, INTERVAL * 4);
  });
}

const file = join(base, "a.txt");
writeFileSync(file, "one\n");
const [grew, stopGrew] = watched(file);
await settled();
appendFileSync(file, "two\n");
console.log("grew   ", await grew());
appendFileSync(file, "three\n");
console.log("grew   ", await grew());
stopGrew();

// A path that is not there answers zeroes, and does so at once rather than at
// the first interval: node reports the failed first stat rather than storing
// it, so a listener hears about a file that was missing all along.
const later = join(base, "later.txt");
const [step, stopStep] = watched(later);
console.log("missing", await step());
writeFileSync(later, "hello");
console.log("appears", await step());
unlinkSync(later);
console.log("removed", await step());
stopStep();

// Two listeners on one path are one watcher, because node keys them by path.
// Taking one off leaves the other on it.
const shared = join(base, "shared.txt");
writeFileSync(shared, "1");
const heard: string[] = [];
const first = (curr: Stats) => heard.push(`first:${curr.size}`);
const second = (curr: Stats) => heard.push(`second:${curr.size}`);
const w = watchFile(shared, { interval: INTERVAL }, first);
watchFile(shared, { interval: INTERVAL }, second);
const [change, stopChange] = watched(shared);
await settled();
appendFileSync(shared, "23");
await change();
console.log("both   ", heard.sort().join(" "));

unwatchFile(shared, second);
appendFileSync(shared, "456");
await change();
console.log("one off", heard.slice(2).join(" "));

// The handle answers itself from both, which is what lets them chain. `stop`
// is exercised in `tests/leaks/watch_file.ts` rather than here: node has it
// at run time and node's own types do not declare it, so calling it in a file
// this suite runs `tsc --strict` over would be an error tsc is right about.
console.log("chains ", w.unref().ref() === w);
unwatchFile(shared, first);
stopChange();

rmSync(base, { recursive: true });
console.log("done");
