// A worker started on a file held as a value and handed a record, every turn.
//
//   ./target/release/ferrits --stats tests/leaks/worker_data.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// `workerData` is copied on the thread that starts the worker and is the
// worker's from then on, so the copy is made on one thread and let go of on
// another, by one of three owners. A worker that reads it turns it into the
// cell `workerData` answers, once, and lets go of that as its thread ends. One
// that never reads it lets go of the copy itself. And the copy of a turn
// whose worker is stopped before it ran a statement goes with the worker.
//
// What crosses the port each way is a union: a question spread into a literal
// with its number, one layout for each member, and an answer that is one of
// two layouts, each copied as whichever it is.
import { Worker } from "node:worker_threads";

interface Handed {
  label: string;
  turn: number;
  tags: string[];
  inner: { depth: number; quiet?: boolean };
}

type Ask = { op: "sum"; values: number[] } | { op: "join"; words: string[] };
type Told = { total: number } | { text: string; reads: boolean };

const entry = (): URL => new URL("./workers/handed.ts", import.meta.url);
const N = Number(process.argv[2] ?? "500");

let made = 0;
let seen = 0;

function one(): void {
  const file = entry();
  const workerData: Handed = {
    label: "turn " + made,
    turn: made,
    tags: ["a" + made, "b" + made],
    inner: { depth: made % 3, quiet: made % 2 === 0 ? true : undefined },
  };
  const w = new Worker(file, { workerData });
  const ask: Ask = made % 2 === 0 ? { op: "sum", values: [made, 1, 2] } : { op: "join", words: ["x", "y" + made] };
  w.on("message", (told: Told) => {
    seen += "total" in told ? told.total : told.text.length + (told.reads ? 1 : 0);
    w.terminate();
  });
  w.on("exit", (_code: number) => {
    made++;
    if (made === N) console.log("seen " + seen);
    else one();
  });
  // A third of the turns stop the worker with nothing asked, which is the
  // turn whose worker may never read what it was handed.
  if (made % 3 === 2) w.terminate();
  else w.postMessage({ ...ask, id: made });
}

one();
