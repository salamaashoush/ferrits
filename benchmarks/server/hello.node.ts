// The same service under node, through `node:http`, which is node's fastest
// path to it. `hello.ferrits.ts` beside it is the Web-standard handler and
// `hello.bun.ts` is bun's own.
//
// Port zero and a printed port, because a fixed one collides with whatever
// else on the machine already has it and that failure reads as a slow server.
import http from "node:http";

const body = "Hello, World!";
const server = http.createServer((_req, res) => {
  res.writeHead(200, { "content-type": "text/plain" });
  res.end(body);
});
server.listen(0, "127.0.0.1", () => {
  const addr = server.address();
  const port = typeof addr === "object" && addr !== null ? addr.port : 0;
  console.log("port:" + port);
});
