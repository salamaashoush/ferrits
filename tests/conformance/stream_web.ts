// `node:stream/web`, which is a specifier and not a surface. Every class it
// exports is already a global here, the standard having put them there, so
// what this pins is that the import binds the same thing the bare name does
// and that a program written against node's spelling compiles unchanged.
//
// Both spellings, because node resolves `stream/web` as well as the prefixed
// one and `module.builtinModules` carries the bare form.
import {
  ReadableStream,
  TransformStream,
  WritableStream,
  TextDecoderStream,
  CompressionStream,
  DecompressionStream,
} from "node:stream/web";
import { TextEncoderStream } from "stream/web";

const source = new ReadableStream<string>({
  start(c): void {
    c.enqueue("one");
    c.enqueue("two");
    c.close();
  },
});

const upper = new TransformStream<string, string>({
  transform(chunk, c): void {
    c.enqueue(chunk.toUpperCase());
  },
});

const seen: string[] = [];
const sink = new WritableStream<string>({
  write(chunk): void {
    seen.push(chunk);
  },
});

await source.pipeThrough(upper).pipeTo(sink);
console.log(seen.join(" "));

// The two that are a constructor and nothing else: what `new` answers is a
// `TransformStream`, so the halves below are the ones the class above has.
const gzip = new CompressionStream("gzip");
const gunzip = new DecompressionStream("gzip");
const writer = gzip.writable.getWriter();
const round = gzip.readable.pipeThrough(gunzip).pipeThrough(new TextDecoderStream());
await writer.write(new TextEncoder().encode("round trip"));
await writer.close();
const back = round.getReader();
let text = "";
for (;;) {
  const { value, done } = await back.read();
  if (done || value === undefined) break;
  text += value;
}
console.log(text);

// `TextEncoderStream` under the bare specifier, which is the same class.
// Piped rather than written into, because a writer whose reader nobody is
// holding fills the queue and never returns.
const words = new ReadableStream<string>({
  start(c): void {
    c.enqueue("ab");
    c.close();
  },
});
const encoded = words.pipeThrough(new TextEncoderStream()).getReader();
let count = 0;
for (;;) {
  const { value, done } = await encoded.read();
  if (done || value === undefined) break;
  count += value.length;
}
console.log(count);
