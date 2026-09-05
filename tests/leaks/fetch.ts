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
//   a body read as a document, which is an `unknown` and everything under it.
//   a body read as an `ArrayBuffer`, which is the object that owns the bytes
//     rather than a view of them.
//   a response cloned, which is two messages and two header sets over one body.
//   a body read through the stream, which is a counted object per response and
//     a counted chunk per read, and is also the path where the response is
//     handed over before its body has arrived.
//   the same request through node's own client, which is the same object under
//     the other surface: a listener list per request and a message handed to
//     one rather than settled into a promise. A listener that captures the
//     request it is on is the cycle every emitter here has, and a request is
//     terminal when it has answered.
//
// The redirect is the interesting case: a chain that is abandoned halfway has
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
  if (url === "/big") {
    // Past the stream's watermark, so the reads stop and start again and the
    // request outlives every step that was holding it.
    res.end("x".repeat(100_000));
    return;
  }
  if (url === "/doc") {
    res.setHeader("content-type", "application/json");
    res.end('{"n":3,"s":"x"}');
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

  const doc = await fetch(base + "/doc");
  const parsed = await doc.json();
  if (
    typeof parsed === "object" && parsed !== null && !Array.isArray(parsed) &&
    "n" in parsed
  ) {
    const n = parsed.n;
    if (typeof n === "number") total += n;
  }

  total += (await (await fetch(base + "/")).arrayBuffer()).byteLength;

  const twice = await fetch(base + "/");
  const copied = twice.clone();
  total += (await copied.text()).length + (await twice.text()).length;

  // Read through the stream, which is the path where the response is handed
  // over before its body has arrived and a chunk is a counted value per read.
  const streamed = await fetch(base + "/");
  const body = streamed.body;
  if (body !== null) {
    const reader = body.getReader();
    for (;;) {
      const step = await reader.read();
      const value = step.value;
      if (step.done || value === undefined) break;
      total += value.length;
    }
    reader.releaseLock();
  }

  // Node's own client, which is the same machinery reporting through events.
  await new Promise<void>((done) => {
    const client = http.request(base + "/echo", { method: "POST" });
    client.setHeader("x-mark", "1");
    client.on("response", (answer) => {
      answer.on("data", (chunk) => {
        total += chunk.length;
      });
      answer.on("end", () => done());
    });
    client.end("through the client");
  });

  // The same through a body large enough to pause, which is the path where
  // nothing holds the request between two reads.
  const bulk = await fetch(base + "/big");
  const bulkBody = bulk.body;
  if (bulkBody !== null) {
    const reader = bulkBody.getReader();
    for (;;) {
      const step = await reader.read();
      const value = step.value;
      if (step.done || value === undefined) break;
      total += value.length;
    }
    reader.releaseLock();
  }
}
console.log("bytes", total);
server.close();
