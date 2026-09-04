// An object crossing a port, every turn.
//
//   ./target/release/tsllvm --stats examples/leaks/objports.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes.
//
// An object is the first value to cross a port here that is *copied*. Node's
// `postMessage` structured-clones, so the sender keeps what it had, and the
// copy is a function the emitter wrote for this layout: a block, a `memcpy`
// over the fields that own nothing, and a clone of each field that does.
//
// Four references are in play and each fails differently. The copy the send
// makes, which the message owns and the delivery gives back. The strings
// inside it, which are shared rather than copied and so are counted atomically
// from the send on. The array inside it, whose own elements are the same
// question one level down. And the object the worker builds and sends back,
// which is made on one thread and released on another.
import { Worker } from "node:worker_threads";

interface Job {
  turn: number;
  name: string;
  tags: string[];
  inner: { depth: number; label: string };
}

interface Done {
  turn: number;
  answer: string;
  widths: number[];
}

const N = Number(process.argv[2] ?? "200");

let made = 0;
let chars = 0;

function one(): void {
  const w = new Worker(new URL("./workers/echoobj.ts", import.meta.url));
  w.on("message", (answer: Done) => {
    chars += answer.answer.length + answer.widths.length + answer.turn;
    w.terminate();
  });
  w.on("exit", (_code: number) => {
    made++;
    if (made === N) console.log("chars " + chars);
    else one();
  });
  // The object is built here and never named again, so the reference the send
  // takes on the copy is the only one that outlives the statement.
  const inner = { depth: made, label: "turn-" + made };
  w.postMessage({ turn: made, name: "job-" + made, tags: ["a", "b" + made], inner });
}

one();
