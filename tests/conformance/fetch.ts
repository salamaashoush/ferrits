// `fetch`, against a server written with node's own `http.createServer`.
//
// Nothing here is ours, so bun and node run the same bytes and all three have
// to agree. That is the point of the file: an HTTP client is a great many
// small decisions that are invisible until two engines disagree about one, and
// what is pinned below is the set of them a program can observe.
//
// What is *not* here is the header block the client wrote, and the reason is
// worth the split: node's `fetch` sends `accept-language`, `sec-fetch-mode` and
// `user-agent: node`, and bun sends none of those and a different
// `accept-encoding`. Neither is wrong and no file showing them could be
// identical under all three, so they are pinned against node alone in
// `examples/extensions/fetch_wire.ts`.
//
// Ports are the kernel's, so nothing here prints one.
import http from "node:http";

const server = http.createServer((req, res) => {
  const url = req.url ?? "/";
  if (url === "/echo") {
    let body = "";
    req.on("data", (c) => {
      body += new TextDecoder().decode(c);
    });
    req.on("end", () => {
      // The method, the target and the body. What the client put in the
      // header block is `examples/extensions/fetch_wire.ts`, because the two
      // engines do not send the same one.
      res.end(req.method + " " + url + " [" + body + "]");
    });
    return;
  }
  if (url === "/status") {
    res.statusCode = 404;
    res.setHeader("x-mark", "here");
    res.end("missing");
  } else if (url === "/empty") {
    res.statusCode = 204;
    res.end();
  } else if (url === "/moved") {
    res.statusCode = 302;
    res.setHeader("location", "/status");
    res.end();
  } else {
    res.end("root");
  }
});

await new Promise<void>((done) => {
  server.listen(0, "127.0.0.1", () => done());
});
const addr = server.address();
const port = typeof addr === "object" && addr !== null ? addr.port : 0;
const base = "http://127.0.0.1:" + String(port);

async function show(label: string, r: Response): Promise<void> {
  const body = await r.text();
  console.log(label, r.status, JSON.stringify(body));
}

await show("get   ", await fetch(base + "/"));
await show("status", await fetch(base + "/status"));
await show("empty ", await fetch(base + "/empty"));

// A redirect is followed, which is what `redirect` defaults to, so the status
// that comes back is the one at the end of the chain.
await show("moved ", await fetch(base + "/moved"));

// The header a program set, and the two the client sets for it.
const marked = await fetch(base + "/status");
console.log("x-mark", marked.headers.get("x-mark"));
console.log("content-type", marked.headers.get("content-type"));
console.log("missing", marked.headers.get("x-not-here"));
console.log("has", marked.headers.has("X-MARK"), marked.headers.has("x-nope"));
await marked.text();

// The method and the body, which every engine sends the same way.
await show("echo  ", await fetch(base + "/echo"));
await show("post  ", await fetch(base + "/echo", { method: "POST", body: "a body" }));
await show(
  "typed ",
  await fetch(base + "/echo", {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: '{"n":1}',
  }),
);
// Bytes rather than a string, which is a body with no type of its own.
await show(
  "bytes ",
  await fetch(base + "/echo", {
    method: "PATCH",
    body: new TextEncoder().encode("raw"),
  }),
);

// A body may be read once. The second ask is a rejection rather than the bytes
// again, and `bodyUsed` is how a program asks before it makes one.
const once = await fetch(base + "/");
console.log("used before", once.bodyUsed);
console.log("first", await once.text());
console.log("used after", once.bodyUsed);

server.close();
