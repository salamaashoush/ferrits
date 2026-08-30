// engines-only: the same program as `http_body.ts`, with the one annotation
// `@types/node` needs and this compiler rejects.
//
// `net.Socket`'s `data` chunk is `string | Buffer` there, because
// `setEncoding` would make it the first. This runtime has no `setEncoding`, so
// its chunk is bytes and its type says so, and the narrowing below is a union
// it cannot represent. Everything else in the two files is identical, which is
// the point: what differs is node's types being wider than node's runtime.
//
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
  // `@types/node` types a `data` chunk `string | Buffer`, because
  // `setEncoding` would make it the first. Nothing here calls that, so this
  // narrows rather than converts.
  client.on("data", (c: Uint8Array | string) => {
    raw += typeof c === "string" ? c : dec.decode(c);
  });
  client.on("close", () => {
    const at = raw.indexOf("\r\n\r\n");
    console.log("status", raw.split("\r\n")[0]);
    console.log("answer", at < 0 ? raw : raw.slice(at + 4));
    server.close();
  });
});
