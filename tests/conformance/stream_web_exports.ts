// `node:stream/web` exports and `node:http` WebSocket/CloseEvent/MessageEvent re-exports.

import {
  ByteLengthQueuingStrategy,
  CompressionStream,
  CountQueuingStrategy,
  DecompressionStream,
  ReadableStream,
  ReadableStreamDefaultReader,
  ReadableStreamTee,
  TextDecoderStream,
  TextEncoderStream,
  TransformStream,
  WritableStream,
  WritableStreamDefaultWriter,
} from "node:stream/web";
import { CloseEvent, MessageEvent, WebSocket } from "node:http";

// 1. Queuing strategies from `node:stream/web`
const byteStrat = new ByteLengthQueuingStrategy({ highWaterMark: 1024 });
const countStrat = new CountQueuingStrategy({ highWaterMark: 4 });
console.log(
  "strategies:",
  byteStrat.highWaterMark,
  byteStrat.size(new Uint8Array(12)),
  byteStrat[Symbol.toStringTag],
  countStrat.highWaterMark,
  countStrat.size("x"),
  countStrat[Symbol.toStringTag],
);

// 2. ReadableStreamDefaultReader & WritableStreamDefaultWriter
const rs = new ReadableStream<string>({
  start(c) {
    c.enqueue("hello");
    c.enqueue("world");
    c.close();
  },
});
const reader = new ReadableStreamDefaultReader(rs);
const r1 = await reader.read();
const r2 = await reader.read();
const r3 = await reader.read();
reader.releaseLock();
console.log("reader:", r1.value, r1.done, r2.value, r2.done, r3.done);

const written: string[] = [];
const ws = new WritableStream<string>({
  write(chunk) {
    written.push(chunk);
  },
});
const writer = new WritableStreamDefaultWriter(ws);
await writer.write("a");
await writer.write("b");
await writer.close();
console.log("writer:", written.join(","));

// 3. ReadableStreamTee
const teeSrc = new ReadableStream<string>({
  start(c) {
    c.enqueue("x");
    c.enqueue("y");
    c.close();
  },
});
const [b1, b2] = ReadableStreamTee<string>(teeSrc);
async function drainStrings(s: ReadableStream<string>): Promise<string> {
  const out: string[] = [];
  for await (const part of s) out.push(part);
  return out.join("");
}
console.log("tee:", await drainStrings(b1), await drainStrings(b2));

// 4. TransformStream, TextEncoderStream, TextDecoderStream, CompressionStream, DecompressionStream
const upper = new TransformStream<string, string>({
  transform(chunk, c) {
    c.enqueue(chunk.toUpperCase());
  },
});
const payload = new ReadableStream<string>({
  start(c) {
    c.enqueue("web streams");
    c.close();
  },
});
const roundTripped = payload
  .pipeThrough(upper)
  .pipeThrough(new TextEncoderStream())
  .pipeThrough(new CompressionStream("gzip"))
  .pipeThrough(new DecompressionStream("gzip"))
  .pipeThrough(new TextDecoderStream());
console.log("pipeline:", await drainStrings(roundTripped));

// 5. `node:http` WebSocket / CloseEvent / MessageEvent re-exports
console.log(
  "http ws states:",
  WebSocket.CONNECTING,
  WebSocket.OPEN,
  WebSocket.CLOSING,
  WebSocket.CLOSED,
);
type _HttpCloseEvent = CloseEvent;
type _HttpMessageEvent = MessageEvent;
const describeClose = (e: _HttpCloseEvent): number => e.code;
const describeMessage = (e: _HttpMessageEvent): string => e.origin;
console.log("http event types:", typeof describeClose, typeof describeMessage);
