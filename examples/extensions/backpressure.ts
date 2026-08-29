// A consumer that stops reading stops the reads.
//
// That sentence is what makes `req.body` a stream rather than a queue with a
// promise on it, and it is the whole of what this file checks. The handler
// takes the stream and then does not read it for four hundred milliseconds.
// Four megabytes cannot go anywhere in that time: the connection reads until
// what is queued reaches the mark and then stops, so what the client can push
// is that mark and the socket buffers either side of it, and the rest waits
// for the handler. Without it the server would take the whole body into memory
// while nothing was looking and the write would finish at once.
//
// It is here rather than in `serve.ts` because what it measures is a duration
// rather than an answer, and a duration needs a payload chosen against the
// machine: at four megabytes it sometimes passed and sometimes did not,
// because that is exactly what a loopback socket here will buffer, and a test
// that flakes is worse than no test. The size below is what fixes that, not
// anything about which engine is running it.
import { serve } from "node:http";
import { connect } from "node:net/promises";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

const server = await serve(0, async (req: Request): Promise<Response> => {
  const stream = req.body;
  if (stream === null) return new Response("no body");
  // Taken and then left alone, which is what makes the measurement on the
  // other side deterministic: the appetite is zero from here until the loop
  // below starts, rather than from wherever the first read happened to land.
  await new Promise<void>((resolve) => setTimeout(() => resolve(), 400));
  let bytes = 0;
  for await (const chunk of stream) bytes += chunk.length;
  return new Response("bytes " + bytes);
});
const port = server.port;

// Eight megabytes, which is twice what a loopback socket here will buffer:
// `net.inet.tcp.autosndbufmax` and `autorcvbufmax` are four megabytes each, so
// a payload at that size sometimes fits entirely and the measurement is then
// about the buffers rather than about the server.
let text = "0123456789abcdef";
for (let i = 0; i < 19; i++) text = text + text;
const payload = encoder.encode(text);

const c = await connect(port);
await c.write(encoder.encode(
  "POST /x HTTP/1.1\r\nHost: h\r\nContent-Length: " + payload.length
    + "\r\nConnection: close\r\n\r\n",
));
const start = Date.now();
await c.write(payload);
const waited = Date.now() - start;

const buf = new Uint8Array(65536);
let all = "";
for (;;) {
  const n = await c.read(buf);
  if (n === 0) break;
  all += decoder.decode(buf.slice(0, n));
}
await c.close();

console.log("payload:", payload.length);
console.log("the write waited for the reader:", waited >= 300);
console.log("all of it arrived:", all.indexOf("bytes " + payload.length) > 0);
await server.close();
console.log("closed");

export {};
