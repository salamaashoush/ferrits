// A request body, read the way node's own surface reads one: `data` then
// `end`, on the message the request listener was handed.
//
// Everything here is node's own, so the engines run this file too. What stops
// it being a conformance case is one annotation, and it is the same one
// `http_server.ts` beside this has: `@types/node` types a `net.Socket`'s
// `data` chunk `string | Buffer`, because `setEncoding` would make it the
// first. This runtime has no `setEncoding`, so its chunk is bytes and its type
// says so, and the narrowing tsc wants is a union this compiler cannot
// represent. The reference beside this file is the same program with it.
//
// What is pinned is the ordering, which is the whole of what an event surface
// observably is. A listener registers on the line after it was handed the
// request and returns; the bytes arrive after that, so the count below is not
// zero. A body delivered inside the emit would arrive before anything had
// asked for it, and every one of these programs would read an empty string.
//
// The rest is what an API endpoint is: read the body, parse it, answer JSON.
// `JSON.parse` answers an `unknown`, so reading a field out of it is three
// tests, and those three are exactly what `tsc --strict` asks for too.
import http from "node:http";
import net from "node:net";

const dec = new TextDecoder();
const enc = new TextEncoder();

const server = http.createServer((req, res) => {
  let body = "";
  let chunks = 0;
  req.on("data", (c) => {
    chunks++;
    body += dec.decode(c);
  });
  req.on("end", () => {
    console.log("method", req.method, "url", req.url);
    console.log("content-type", req.headers["content-type"]);
    console.log("read a chunk", chunks > 0, "bytes", body.length);
    const parsed = JSON.parse(body);
    let name = "?";
    let n = 0;
    if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)) {
      const v = parsed["name"];
      if (typeof v === "string") name = v;
      const k = parsed["n"];
      if (typeof k === "number") n = k;
    }
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify({ ok: true, name, doubled: n * 2 }));
  });
});

server.listen(0, "127.0.0.1", () => {
  const a = server.address();
  const port = a !== null && typeof a !== "string" ? a.port : 0;
  const client = net.connect(port, "127.0.0.1");
  let raw = "";
  const payload = '{"name":"ada","n":21}';
  client.on("connect", () => {
    client.write(enc.encode(
      "POST /todos HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n" +
      "Content-Length: " + String(payload.length) +
      "\r\nConnection: close\r\n\r\n" + payload));
  });
  client.on("data", (c) => { raw += dec.decode(c as Buffer); });
  client.on("close", () => {
    const at = raw.indexOf("\r\n\r\n");
    console.log("status", raw.split("\r\n")[0]);
    console.log("answer", at < 0 ? raw : raw.slice(at + 4));
    server.close();
  });
});
