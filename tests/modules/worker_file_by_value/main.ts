// A worker whose file is a value: `node:worker_threads` is held in an object,
// the URL comes out of a helper and sits in a variable, and `workerData` is a
// record rather than a `SharedArrayBuffer`. Which of the two files a thread
// runs is decided by the value it was started with.
import { builtin } from "./builtin.ts";
import { shout, whisper } from "./entries.ts";
import type { Settings } from "./settings.ts";

interface Turn {
  entry: URL | string;
  data: Settings;
  word: string;
}

const base: Settings = { prefix: ">", repeat: 2, tags: ["a", "b"], limits: { min: 1, max: 9 } };
const turns: Turn[] = [
  { entry: shout(), data: base, word: "one" },
  { entry: whisper(), data: { ...base, prefix: "~", tags: ["x", "y", "z"] }, word: "TWO" },
  { entry: shout(), data: { ...base, repeat: 1, loud: true, note: "last" }, word: "three" },
  // A path rather than a URL, which node takes where it is absolute.
  { entry: builtin.url.fileURLToPath(whisper()), data: base, word: "FOUR" },
];

function run(at: number): void {
  const turn = turns[at];
  if (!turn) return;
  const entry = turn.entry;
  const workerData = turn.data;
  const worker =
    typeof entry === "string"
      ? new builtin.workers.Worker(entry, { workerData })
      : new builtin.workers.Worker(entry, { workerData, name: `turn-${at}` });
  worker.on("message", (answer: string) => console.log(answer));
  worker.on("exit", (code: number) => {
    console.log("exit", code);
    run(at + 1);
  });
  worker.postMessage(turn.word);
}

// The copy is the worker's: what is written here afterwards does not reach it.
run(0);
base.prefix = "changed";
base.tags.push("late");
console.log("main", builtin.workers.isMainThread, builtin.workers.workerData);
