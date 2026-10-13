// A structured clone of a value that is one of several layouts: each member
// is copied by its own, whichever the value is, as a whole value and as a
// property of another. Node's clone has no such limit, a value there being
// whatever it is when the clone meets it.
import { MessageChannel } from "node:worker_threads";

type Shape = { kind: "circle"; r: number; tags: string[] } | { kind: "rect"; w: number; h: number; label?: string };
type Task = { whole: string; parts: number } | { part: { name: string; sizes: number[] } };

interface Flags {
  on?: boolean;
  off?: boolean;
  count: number;
}

interface Holder {
  shape: Shape;
  task: Task;
  either: string | number[];
  flags: Flags;
}

function area(s: Shape): string {
  return s.kind === "circle" ? `circle ${s.r} [${s.tags.join(",")}]` : `rect ${s.w}x${s.h} ${s.label}`;
}

function job(t: Task): string {
  return "part" in t ? `part ${t.part.name} ${t.part.sizes.join("+")}` : `whole ${t.whole} x${t.parts}`;
}

// A union told apart by a discriminant: the copy is the member the value is,
// and writing to it leaves the original as it was.
const shapes: Shape[] = [
  { kind: "circle", r: 2, tags: ["round"] },
  { kind: "rect", w: 3, h: 4 },
  { kind: "rect", w: 1, h: 1, label: "unit" },
];
for (const shape of shapes) {
  const copy = structuredClone(shape);
  if (copy.kind === "circle") copy.tags.push("copied");
  else copy.label = "copied";
  console.log(area(shape), "|", area(copy), copy === shape);
}

// One told apart by which properties it has.
const tasks: Task[] = [{ whole: "a", parts: 2 }, { part: { name: "p", sizes: [1, 2, 3] } }];
for (const task of tasks) {
  const copy = structuredClone(task);
  if ("part" in copy) copy.part.sizes.push(4);
  else copy.parts += 1;
  console.log(job(task), "|", job(copy));
}

// A string or an array, as a value of its own.
const eithers: (string | number[])[] = ["word", [1, 2]];
for (const either of eithers) {
  const copy = structuredClone(either);
  if (typeof copy !== "string") copy.push(3);
  console.log(typeof either === "string" ? either : either.join(","), "|", typeof copy === "string" ? copy : copy.join(","));
}

// Both as properties, beside a union of a string and an array and two
// booleans that may not be there.
const holders: Holder[] = [
  { shape: shapes[0]!, task: tasks[1]!, either: "text", flags: { on: true, count: 1 } },
  { shape: shapes[2]!, task: tasks[0]!, either: [7, 8], flags: { off: false, count: 2 } },
];
for (const holder of holders) {
  const copy = structuredClone(holder);
  copy.flags.count += 10;
  if (typeof copy.either !== "string") copy.either.push(9);
  const either = (h: Holder): string => (typeof h.either === "string" ? h.either : h.either.join(","));
  const flags = (h: Holder): string => `${h.flags.on}/${h.flags.off}/${h.flags.count}`;
  console.log(area(copy.shape), "|", job(copy.task), "|", either(holder), either(copy), "|", flags(holder), flags(copy));
  console.log(copy.shape === holder.shape, copy.task === holder.task, copy.flags === holder.flags);
}

// And across a port, where what arrives is read at the listener's type: one
// channel for each union, the second opened as the first closes. Its last
// message carries a view over a buffer the send moves: the view arrives over
// the moved bytes at the length it had, and the sender's reads empty.
function sendTasks(): void {
  const { port1, port2 } = new MessageChannel();
  let heard = 0;
  port2.on("message", (message: Task | { bytes: Uint8Array; size: number }) => {
    if ("bytes" in message) console.log("port bytes", message.bytes.length, Array.from(message.bytes).join(","), message.size);
    else console.log("port", job(message));
    if (++heard === tasks.length + 1) port2.close();
  });
  for (const task of tasks) port1.postMessage(task);
  const bytes = new Uint8Array([5, 6, 7, 8]).subarray(1, 3);
  port1.postMessage({ bytes, size: bytes.byteLength }, [bytes.buffer as ArrayBuffer]);
  console.log("sender's view", bytes.length);
}

const { port1, port2 } = new MessageChannel();
let heard = 0;
port2.on("message", (shape: Shape) => {
  console.log("port", area(shape));
  if (++heard === shapes.length) port2.close();
});
port2.on("close", sendTasks);
for (const shape of shapes) port1.postMessage(shape);
