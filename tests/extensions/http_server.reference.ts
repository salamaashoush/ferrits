// engines-only: the same program as `http_server.ts`, with the one annotation
// `@types/node` needs and this compiler rejects.
//
// `net.Socket`'s `data` chunk is `string | Buffer` there, because `setEncoding`
// would make it the first. This runtime has no `setEncoding`, so its chunk is
// bytes and its type says so, and the narrowing below is a union it cannot
// represent. Everything else in the two files is identical, which is the
// point: what differs is node's types being wider than node's runtime.
//
// The client is a socket rather than an HTTP client because the framing is
// half of what is being pinned. Node's rule follows from when the head has to
// go out: `end(body)` on its own knows the length and sends a
// `content-length`, and a `write` before it does not, so the head is already
// gone by the time the length is known and the body is chunked. A `write`
// corks the message until the tick queue runs, so everything written in that
// tick, `end`'s own chunk included, is one chunk. Reading it through an HTTP
// client would hide exactly that.
//
// The `date` header and the port are not printed: one is the clock and the
// other is the kernel's.
import http from "node:http";
import net from "node:net";

const dec = new TextDecoder();
const enc = new TextEncoder();

// Everything up to the blank line, then the body as it was framed.
function split(raw: string): string {
  const at = raw.indexOf("\r\n\r\n");
  return at < 0 ? raw : raw.slice(at + 4);
}

const server = http.createServer((req, res) => {
  console.log("request", req.method, req.url);
  // Node lower-cases header names, because HTTP's are case-insensitive and an
  // object's keys are not.
  console.log("host present", req.headers["host"] !== undefined);
  console.log("x-probe", req.headers["x-probe"]);
  res.setHeader("content-type", "text/plain");
  res.writeHead(201);
  // Two writes and then an end, which is the shape that has to be chunked.
  res.write("hello ");
  res.end("world");
});

server.listen(0, "127.0.0.1", () => {
  const a = server.address();
  const port = a !== null && typeof a !== "string" ? a.port : 0;
  const client = net.connect(port, "127.0.0.1");
  let raw = "";
  client.on("connect", () => {
    client.write(enc.encode(
      "GET /probe HTTP/1.1\r\nHost: x\r\nX-Probe: yes\r\nConnection: close\r\n\r\n"));
  });
  // `@types/node` types a `data` chunk `string | Buffer`, because
  // `setEncoding` would make it the first. Nothing here calls that, so this
  // narrows rather than converts.
  client.on("data", (c: Uint8Array | string) => {
    raw += typeof c === "string" ? c : dec.decode(c);
  });
  client.on("close", () => {
    console.log("status", raw.split("\r\n")[0]);
    console.log("chunked", raw.toLowerCase().includes("transfer-encoding: chunked"));
    console.log("no content-length", !raw.toLowerCase().includes("content-length"));
    console.log("content-type kept", raw.toLowerCase().includes("content-type: text/plain"));
    console.log("body", JSON.stringify(split(raw)));
    server.close();
  });
});
