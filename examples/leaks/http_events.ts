// `http.createServer` answering requests, and `net.connect` making them.
//
//   ./target/release/tsllvm build --stats examples/leaks/http_events.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. Two things meet
// here and both were once wrong.
//
// The response: `createServer` is an adapter, so every request builds a
// `ServerResponse` and a promise that `end` settles, and the machinery that
// renders it is `serve`'s. A reference miscounted anywhere along that path is
// one message or one promise per request.
//
// The body: a request listener registers for `data` and `end` and returns, and
// the bytes are handed over after that. The listeners captured the message
// they are on, which is a cycle, and what breaks it is the body being over.
//
// The client: `net.connect` answers a socket before it is connected and
// reports through an event, so the promise the name lookup made is this side's
// and nothing reads it. It still has to be released. It was not, which is
// eighty bytes per connection and is what this file was written after.
import http from "node:http";
import net from "node:net";
const TURNS = Number(process.argv[2] ?? "200");
const enc = new TextEncoder();

const server = http.createServer((req, res) => {
  res.setHeader("x-probe", req.url);
  res.writeHead(200);
  // The body, read the way node's surface reads one. This is a cycle by
  // construction: the message holds the listener, the listener holds the
  // closure, and the closure captured the message and the response. Nothing
  // here collects a cycle, so the listeners are released when the body is over
  // rather than when the message's count falls, which is a deterministic point
  // and the same rule a socket's listeners follow.
  let seen = 0;
  req.on("data", (c) => { seen += c.length; });
  req.on("end", () => {
    res.write("a");
    res.end(String(seen));
  });
});

let done = 0;
let port = 0;

function one(): void {
  const c = net.connect(port, "127.0.0.1");
  c.on("connect", () => {
    c.write(enc.encode(
      "POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nConnection: close\r\n\r\n" +
      "hello"));
  });
  c.on("data", () => { });
  c.on("close", () => {
    done++;
    if (done >= TURNS) { server.close(); console.log(done > 0); return; }
    one();
  });
}

server.listen(0, "127.0.0.1", () => {
  const a = server.address();
  port = a !== null && typeof a !== "string" ? a.port : 0;
  one();
});
