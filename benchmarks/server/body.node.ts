// The same service under node, through `node:http`, which is node's fastest
// path to it. A body here is neither a value nor a promise: it is whatever the
// `data` listeners collected by the time `end` fired, which is the shape the
// other two files argue against and is also node's fastest.
import http from "node:http";

const server = http.createServer((req, res) => {
  const chunks: Buffer[] = [];
  req.on("data", (chunk: Buffer) => {
    chunks.push(chunk);
  });
  req.on("end", () => {
    const out = "len:" + Buffer.concat(chunks).toString("utf8").length;
    res.writeHead(200, {
      "content-type": "text/plain",
      "content-length": Buffer.byteLength(out),
    });
    res.end(out);
  });
});
server.listen(0, "127.0.0.1", () => {
  const addr = server.address();
  const port = typeof addr === "object" && addr !== null ? addr.port : 0;
  console.log("port:" + port);
});
