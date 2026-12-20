// R2 Wave 3: Web API parity conformance (Performance, SubtleCrypto,
// WebAssembly.Memory, node:stream/web namespace, node:http re-exports).

import * as web from "node:stream/web";
import * as http from "node:http";
import { WebSocket as HttpWebSocket } from "node:http";

function hex(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf);
  let out = "";
  for (let i = 0; i < bytes.length; i++) {
    out += bytes[i]!.toString(16).padStart(2, "0");
  }
  return out;
}

// 1. Performance timing & user timing marks/measures
const t0 = performance.now();
console.log("perf clock:", typeof t0 === "number" && t0 >= 0, performance.timeOrigin > 0);

performance.clearMarks();
performance.clearMeasures();
const m1 = performance.mark("r2-start");
const m2 = performance.mark("r2-end");
const meas = performance.measure("r2-span", "r2-start", "r2-end");
console.log(
  "perf entries:",
  m1.name,
  m1.entryType,
  m1.duration,
  m2.name,
  meas.name,
  meas.entryType,
  meas.duration >= 0,
);
console.log(
  "perf counts:",
  performance.getEntriesByType("mark").length,
  performance.getEntriesByType("measure").length,
  performance.getEntriesByName("r2-start").length,
);
performance.clearMarks("r2-start");
console.log("perf after clear one:", performance.getEntriesByType("mark").length);
performance.clearMarks();
performance.clearMeasures();
console.log(
  "perf after clear all:",
  performance.getEntriesByType("mark").length,
  performance.getEntriesByType("measure").length,
);

// 2. SubtleCrypto digest + HMAC generateKey / sign / verify
const enc = new TextEncoder();
const dec = new TextDecoder();
const digestBuf = await crypto.subtle.digest("SHA-256", enc.encode("ferrits"));
console.log("subtle sha256:", hex(digestBuf));

const hmacKey = await crypto.subtle.generateKey(
  { name: "HMAC", hash: "SHA-256" },
  true,
  ["sign", "verify"],
);
const msg = enc.encode("wave3-payload");
const sig = await crypto.subtle.sign("HMAC", hmacKey, msg);
const verifiedOk = await crypto.subtle.verify("HMAC", hmacKey, sig, msg);
const verifiedBad = await crypto.subtle.verify("HMAC", hmacKey, sig, enc.encode("tampered"));
console.log("subtle hmac:", sig.byteLength, verifiedOk, verifiedBad);

// 3. WebAssembly.Memory
const mem = new WebAssembly.Memory({ initial: 1, maximum: 2 });
const initialBytes = mem.buffer.byteLength;
const prevPages = mem.grow(1);
const grownBytes = mem.buffer.byteLength;
console.log("wasm memory:", initialBytes, prevPages, grownBytes);

// 4. node:stream/web namespace exports
const bq = new web.ByteLengthQueuingStrategy({ highWaterMark: 128 });
const cq = new web.CountQueuingStrategy({ highWaterMark: 4 });
console.log("stream/web strategies:", bq.highWaterMark, bq.size(new Uint8Array(10)), cq.highWaterMark, cq.size("a"));

const rs = new web.ReadableStream<Uint8Array>({
  start(c) {
    c.enqueue(enc.encode("ok"));
    c.close();
  },
});
const reader = new web.ReadableStreamDefaultReader(rs);
const chunk1 = await reader.read();
const chunk2 = await reader.read();
reader.releaseLock();
console.log("stream/web reader:", chunk1.value ? dec.decode(chunk1.value) : "", chunk1.done, chunk2.done);

const compressed = new web.ReadableStream<Uint8Array>({
  start(c) {
    c.enqueue(enc.encode("compressed-ok"));
    c.close();
  },
})
  .pipeThrough(new web.CompressionStream("gzip"))
  .pipeThrough(new web.DecompressionStream("gzip"))
  .pipeThrough(new web.TextDecoderStream());

let piped = "";
for await (const part of compressed) {
  piped += part;
}
console.log("stream/web pipe:", piped);

// 5. node:http namespace & WebSocket re-export
const agent = new http.Agent();
console.log(
  "http:",
  agent.keepAlive,
  http.STATUS_CODES[200],
  http.METHODS.includes("GET"),
  HttpWebSocket.CONNECTING,
  HttpWebSocket.OPEN,
  HttpWebSocket.CLOSING,
  HttpWebSocket.CLOSED,
);
