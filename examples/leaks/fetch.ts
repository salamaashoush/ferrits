// A request made every turn, and everything it built given back.
//
//   ./target/release/tsllvm build --stats examples/leaks/fetch.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. A client is where
// a counting mistake is worst for the same reason a server is: it is not one
// leak but one per request, and the process that would have run for a month
// falls over in an afternoon with nothing in the output to say why.
//
// The connection is kept between turns on purpose, so what is being counted is
// the per-request cost and not the socket: a pool that grew by one a turn
// would show here as surely as a message that was never released. Six shapes,
// and every one after the first is where a count can go wrong.
//
//   a plain request whose body is read as text, which is the ordinary path and
//     the one the other five are measured against.
//   a request with a header set built at the call, which is a `Headers` and one
//     string per name, all of them built per turn.
//   a request with a body, which the writer copies into the request bytes and
//     must not hold after.
//   a response whose body is read as bytes rather than as text, which is the
//     other of the two ways a body leaves the runtime.
//   a response nobody reads at all, which is the path where the buffer is
//     dropped rather than handed over, and is the one a `head` request takes.
//   a redirect, which builds a message and throws it away before building the
//     one that is answered, and re-resolves the URL each time round.
//
// The last one is the interesting case: a chain that is abandoned halfway has
// a response, a header set and a parsed URL live at the moment it is thrown
// away, and none of the three has anybody obvious to release it.
import http from "node:http";

const turns = Number(process.argv[2] ?? "200");

const server = http.createServer((req, res) => {
  const url = req.url ?? "/";
  if (url === "/moved") {
    res.statusCode = 302;
    res.setHeader("location", "/");
    res.end();
    return;
  }
  if (url === "/echo") {
    let n = 0;
    req.on("data", (c) => {
      n += c.length;
    });
    req.on("end", () => {
      res.end("took " + String(n));
    });
    return;
  }
  res.end("body");
});

await new Promise<void>((done) => {
  server.listen(0, "127.0.0.1", () => done());
});
const addr = server.address();
const port = typeof addr === "object" && addr !== null ? addr.port : 0;
const base = "http://127.0.0.1:" + String(port);

let total = 0;
for (let i = 0; i < turns; i++) {
  total += (await (await fetch(base + "/")).text()).length;

  const withHeaders = await fetch(base + "/", {
    headers: { "x-one": "1", "x-two": "2", accept: "text/plain" },
  });
  total += (await withHeaders.text()).length;

  total += (await (await fetch(base + "/echo", {
    method: "POST",
    body: "a body of some length",
  })).text()).length;

  total += (await (await fetch(base + "/")).bytes()).length;

  // Nothing reads this one, which is the path that frees the buffer rather
  // than handing it over.
  const unread = await fetch(base + "/");
  total += unread.status;

  total += (await (await fetch(base + "/moved")).text()).length;
}
console.log("bytes", total);
server.close();
