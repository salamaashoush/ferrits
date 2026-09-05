// engines-only: the same program as `http_wire.ts`, with the one narrowing
// `@types/node` needs and this compiler rejects.
//
// The reference for `http_wire.ts`, which differs by that narrowing alone.
//
// `@types/node` gives a socket's `data` chunk `string | Buffer`, because
// `setEncoding` would make it the first. This runtime has no `setEncoding`, so
// its chunk is bytes and its type says so, and neither file can be written to
// satisfy both checkers. Everything else here is the same program.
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
    raw += typeof d === "string" ? d : dec.decode(d);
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
