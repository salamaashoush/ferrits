// engines-only: `serve` and `net/promises` are declared and not built here, so
// this compiles under the engines and not under ferrits. `backpressure.ts`
// beside it is the same service.
//
// The same service written against node's own `http` and `net`. A node request
// is already a stream and already pushes back, so the difference between the
// two files is only in how the body is reached: there it is a `ReadableStream`
// taken off the request, here it is the request.
import http from "node:http";
import net from "node:net";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

function listen(): Promise<http.Server> {
  return new Promise((resolve) => {
    const s = http.createServer(async (req, res) => {
      await new Promise<void>((done) => setTimeout(() => done(), 400));
      let bytes = 0;
      for await (const chunk of req) bytes += (chunk as Buffer).length;
      const out = "bytes " + bytes;
      res.writeHead(200, {
        "content-type": "text/plain;charset=UTF-8",
        "content-length": Buffer.byteLength(out),
      });
      res.end(out);
    });
    s.listen(0, "127.0.0.1", () => resolve(s));
  });
}

let text = "0123456789abcdef";
for (let i = 0; i < 19; i++) text = text + text;
const payload = encoder.encode(text);

const server = await listen();
const addr = server.address();
const port = typeof addr === "object" && addr !== null ? addr.port : 0;

const answer = await new Promise<{ waited: number; text: string }>((resolve, reject) => {
  const c = net.connect({ port, host: "127.0.0.1" });
  let all = "";
  let waited = 0;
  c.on("connect", () => {
    c.write(encoder.encode(
      "POST /x HTTP/1.1\r\nHost: h\r\nContent-Length: " + payload.length
        + "\r\nConnection: close\r\n\r\n",
    ));
    const start = Date.now();
    c.write(payload, () => {
      waited = Date.now() - start;
    });
  });
  c.on("data", (chunk: Buffer) => {
    all += decoder.decode(chunk);
  });
  c.on("end", () => resolve({ waited, text: all }));
  c.on("error", reject);
});

console.log("payload:", payload.length);
console.log("the write waited for the reader:", answer.waited >= 300);
console.log("all of it arrived:", answer.text.indexOf("bytes " + payload.length) > 0);
server.close();
console.log("closed");

export {};
