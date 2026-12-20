// `node:stream/consumers`, which is a stream drained into the value it holds.
// Six names over one drain, and both stream kinds go through it: a `Readable`
// and a `ReadableStream` are the same pair from the loop's side, a promise per
// step and a question about whether it was the last.
//
// A chunk is a string or bytes, which is node's own signature. `text` keeps a
// string chunk as it is and decodes a byte one, which is why a stream of
// strings and the same text as bytes drain to the same answer; the five
// byte-shaped drains encode a string chunk as the UTF-8 `Buffer.from` makes
// of it.
import { text, json, bytes, buffer, arrayBuffer, blob } from "node:stream/consumers";
import { text as bareText } from "stream/consumers";
import { Readable } from "node:stream";
import fs from "node:fs";
import { builtinModules } from "node:module";

const path = "/tmp/ferrits-stream-consumers.json";
fs.writeFileSync(path, '{"n":[1,2,3],"s":"x"}');

console.log(await text(fs.createReadStream(path)));

// `unknown` rather than node's `any`, which is the same value said honestly:
// what comes back is narrowed before it is read. Narrowing it to a record and
// then reading a field of that is `tsc`'s own two steps, and each of them is
// what makes the read safe rather than a cast.
const doc = (await json(fs.createReadStream(path))) as Record<string, unknown>;
console.log("s is", String(doc["s"]));

console.log(
  (await bytes(fs.createReadStream(path))).length,
  (await buffer(fs.createReadStream(path))).length,
  (await arrayBuffer(fs.createReadStream(path))).byteLength,
  (await blob(fs.createReadStream(path))).size,
);

// A stream the program made, under the bare specifier node also resolves.
const made = new ReadableStream<Uint8Array>({
  start(c): void {
    c.enqueue(new TextEncoder().encode("hel"));
    c.enqueue(new TextEncoder().encode("lo"));
    c.close();
  },
});
console.log(await bareText(made));

// An empty stream drains to nothing rather than to a failure.
const empty = new ReadableStream<Uint8Array>({
  start(c): void { c.close(); },
});
console.log(JSON.stringify(await text(empty)));

// A stream of strings, which node's six take as readily as one of bytes.
console.log(await text(Readable.from(["st", "ri", "ngs"])));
console.log((await bytes(Readable.from(["h\u00e9"]))).length);

// And one holding both, where each chunk is whichever of the two it is.
async function* both(): AsyncGenerator<string | Uint8Array> {
  yield "a";
  yield new TextEncoder().encode("b");
  yield "c";
}
console.log(await text(both()));
console.log((await buffer(both())).length);

console.log(builtinModules.includes("stream/consumers"));

fs.unlinkSync(path);
