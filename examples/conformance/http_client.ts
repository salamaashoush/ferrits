// `http.request` and `http.get`, which is node's own client: the program is
// handed a request rather than a promise, writes into it, ends it, and is told
// the answer through a `response` event.
//
// It is the same machinery `fetch` drives, in `runtime/httpc.c`, under the
// other surface. What differs is only where the answer goes, which is the same
// split `net` and `net/promises` already are; the writer, the response parser,
// the connection pool and the redirect handling are one implementation.
//
// Everything here is node's own API, so bun and node run the same bytes and
// all three have to agree. What the request looks like on the wire is
// `examples/extensions/http_client_wire.ts`, where a raw socket is needed to
// see it and node is the only reference.
import http from "node:http";

const dec = new TextDecoder();

const server = http.createServer((req, res) => {
  let body = "";
  req.on("data", (chunk) => {
    body += dec.decode(chunk);
  });
  req.on("end", () => {
    if (req.url === "/fail") {
      res.statusCode = 503;
      res.statusMessage = "Nope";
      res.end("no");
      return;
    }
    res.setHeader("x-echo", String(req.headers["x-mark"]));
    res.statusCode = 201;
    res.end(String(req.method) + " " + String(req.url) + " [" + body + "]");
  });
});

await new Promise<void>((done) => {
  server.listen(0, "127.0.0.1", () => done());
});
const addr = server.address();
const port = typeof addr === "object" && addr !== null ? addr.port : 0;
const base = "http://127.0.0.1:" + String(port);

// A request the program writes into. Nothing is sent until `end`, which is
// what lets a header be set on the line after the call.
await new Promise<void>((done) => {
  const req = http.request(base + "/p", { method: "POST" });
  req.setHeader("x-mark", "yes");
  console.log("header back", req.getHeader("x-mark"));
  req.removeHeader("x-gone");
  req.on("response", (res) => {
    console.log("status", res.statusCode, JSON.stringify(res.statusMessage));
    console.log("version", JSON.stringify(res.httpVersion));
    console.log("echo", res.headers["x-echo"]);
    let got = "";
    res.on("data", (chunk) => {
      got += dec.decode(chunk);
    });
    res.on("end", () => {
      console.log("body", JSON.stringify(got));
      console.log("complete", res.complete);
      done();
    });
  });
  // Two writes and an end, which is a body whose length nobody declared.
  req.write("part;");
  req.end("rest");
});

// `get` is `request` with the body ended for you, which is node's whole
// difference between the two.
await new Promise<void>((done) => {
  http.get(base + "/g").on("response", (res) => {
    let got = "";
    res.on("data", (chunk) => {
      got += dec.decode(chunk);
    });
    res.on("end", () => {
      console.log("get", res.statusCode, JSON.stringify(got));
      done();
    });
  });
});

// A status a program acts on rather than an error: the answer arrived and it
// says no, which is not the same as no answer.
await new Promise<void>((done) => {
  http.get(base + "/fail").on("response", (res) => {
    console.log("failed", res.statusCode, JSON.stringify(res.statusMessage));
    res.on("data", () => {});
    res.on("end", () => done());
  });
});

server.close();

// No answer at all, which is the `error` event. The message is the socket
// layer's, which is node's: it says what happened and where.
await new Promise<void>((done) => {
  http.get("http://127.0.0.1:1/").on("error", (e) => {
    console.log("error", e.message);
    done();
  });
});
