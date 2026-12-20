// node's own server surface, the whole `node:http` path: a parser, an
// `IncomingMessage`, a `ServerResponse`, their streams and their listeners,
// once per request. `hello.ferrits.ts` is the Web-standard handler beside it;
// this is the program most node servers are.
//
// A namespace import because scriptc refuses a default one, and the same file
// is what every compiler in `instructions.sh` builds. The server closes after
// the number of requests it was given, so a counter attached to the whole
// process measures that many requests and the start-up.
import * as http from "node:http";

const port = Number(process.argv[2] ?? "8091");
const total = Number(process.argv[3] ?? "20000");
let n = 0;
const server = http.createServer((_req, res) => {
  res.writeHead(200, { "content-type": "text/plain" });
  res.end("hello world");
  if (++n === total) setImmediate(() => server.close());
});
server.listen(port, "127.0.0.1");
