// `node:stream`'s statics: the array that becomes a stream, and the two that
// hand the web stream underneath back.
//
// `Readable` and `Writable` are values here rather than types, which is what
// makes these statics rather than methods. What they answer is the same
// object seen from the other side: `toWeb` is the `ReadableStream` node's
// shape has been an adapter over all along, so the chunks a reader takes are
// the chunks a `data` listener would have seen.
import { Readable, Writable } from "node:stream";
import {
  createReadStream,
  createWriteStream,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = mkdtempSync(join(tmpdir(), "ferrits-statics-"));
const src = join(base, "src.bin");
writeFileSync(src, Buffer.alloc(200000, 7));

// An array behind node's shape. `for await` steps it exactly as it steps a
// stream over a file.
const words: string[] = [];
for await (const w of Readable.from(["one", "two", "three"])) words.push(w);
console.log("from:", words.join(" "));

// The same, as events, and with buffers rather than strings: the chunk type is
// the array's element type and the listener sees one chunk per element.
function counted(): Promise<string> {
  return new Promise<string>((resolve) => {
    const r = Readable.from([Buffer.from("ab"), Buffer.from("cde")]);
    const seen: string[] = [];
    r.on("data", (c) => seen.push("data:" + c.length));
    r.on("end", () => seen.push("end"));
    r.on("close", () => {
      seen.push("close");
      resolve(seen.join(" "));
    });
  });
}
console.log("frombuf:", await counted());

// The chunk a `data` listener is handed is whatever the stream carries, not a
// `Buffer` fixed at the surface: this one hands over strings and the listener
// may call a string's own methods on them.
function shouted(): Promise<string> {
  return new Promise<string>((resolve) => {
    const out: string[] = [];
    const r = Readable.from(["one", "two"]);
    r.on("data", (s) => out.push(s.toUpperCase()));
    r.on("end", () => resolve(out.join(" ")));
  });
}
console.log("strings:", await shouted());

// An empty one ends without ever emitting.
const nothing: string[] = [];
const none: string[] = [];
for await (const w of Readable.from(nothing)) none.push(w);
console.log("empty:", none.length);

// `toWeb`, which is the stream that was underneath the whole time. The
// boundaries are the file's own, so 200,000 bytes come out the way
// `createReadStream` reads them.
const web = Readable.toWeb(createReadStream(src));
const reader = web.getReader();
const sizes: number[] = [];
for (;;) {
  const step = await reader.read();
  if (step.done || step.value === undefined) break;
  sizes.push(step.value.length);
}
console.log("toWeb:", sizes.join(","));

// The write half. A close through the web writer settles once the sink has
// written what it was given, so the file is on disk by the time it resolves.
const out = join(base, "out.bin");
const writer = Writable.toWeb(createWriteStream(out)).getWriter();
await writer.write(Buffer.from("through "));
await writer.write(Buffer.from("the web half"));
await writer.close();
console.log("toWeb wrote:", readFileSync(out, "utf8"));

rmSync(base, { recursive: true, force: true });
