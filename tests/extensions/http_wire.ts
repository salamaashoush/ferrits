// The response head as it goes on the wire, and the fields as they arrive.
//
// An extension for the reason `http_server.ts` beside it is one: a socket's
// chunk is `string | Buffer` to `@types/node`, because `setEncoding` would make
// it the first, and it is bytes here because there is no `setEncoding`. The
// reference differs by exactly that one annotation.
//
// What it pins is the order and the capitalisation, which nothing did before
// and which is visible to anything reading the bytes: node writes what the
// handler set first, in the order it set them, then `date` folded, then
// `Connection` and `Keep-Alive` and the framing capitalised. Writing them the
// other way round is a response that parses the same and is not node's.
//
// The request half is here because a client joins a repeated field before a
// server ever sees two: only a raw socket can send one.
import http from "node:http";
import net from "node:net";

const enc = new TextEncoder();
const dec = new TextDecoder();

const server = http.createServer((req, res) => {
  // The wire's own view of the fields, and the three rules a repeat follows.
  console.log("raw", JSON.stringify(req.rawHeaders));
  console.log("first wins", JSON.stringify(req.headers["host"]));
  console.log("joined", JSON.stringify(req.headers["x-any"]));
  console.log("cookie", JSON.stringify(req.headers["cookie"]));

  res.setHeader("x-a", "1");
  res.statusMessage = "Quite So";
  res.writeHead(201, { "x-from-head": "yes" });
  req.on("data", () => {});
  req.on("end", () => {
    res.end("done");
  });
});

await new Promise<void>((done) => {
  server.listen(0, "127.0.0.1", () => done());
});
const addr = server.address();
const port = addr === null || typeof addr === "string" ? 0 : addr.port;

await new Promise<void>((done) => {
  const c = net.connect(port, "127.0.0.1");
  let raw = "";
  c.on("connect", () => {
    c.write(enc.encode(
      "POST /p HTTP/1.1\r\nHost: h\r\nHost: ignored\r\n" +
        "X-Any: 1\r\nX-Any: 2\r\nCookie: c1\r\nCookie: c2\r\n" +
        "Content-Length: 2\r\nConnection: close\r\n\r\nhi",
    ));
  });
  c.on("data", (d) => {
    raw += dec.decode(d);
  });
  c.on("close", () => {
    // The head, with the one line that is never the same twice folded away.
    const at = raw.indexOf("\r\n\r\n");
    const head = at < 0 ? raw : raw.slice(0, at);
    for (const line of head.split("\r\n")) {
      console.log("| " + line.replace(/^date: .*$/i, "date: <>"));
    }
    console.log("body", JSON.stringify(at < 0 ? "" : raw.slice(at + 4)));
    server.close();
    done();
  });
});
