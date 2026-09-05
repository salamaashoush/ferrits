// What node's own `(req, res)` pair is asked, beyond the four members that
// were here before.
//
// The two halves are one object at run time and two surfaces to a program, and
// what each is asked is different: a request is asked what arrived and a
// response is told what to send. Everything below is node's own API, so bun
// and node run the same bytes and all three have to agree.
//
// What is not here is anything that needs a raw socket to see: a field name
// repeated on the wire, the order the response head is written in, and its
// capitalisation. A client joins repeats before a server ever sees two, and a
// socket's chunk is `string | Buffer` to `@types/node` and bytes here, which is
// the one annotation that cannot be written to satisfy both.
// `examples/extensions/http_wire.ts` is that half, against node.
import http from "node:http";

const enc = new TextEncoder();

const server = http.createServer((req, res) => {
  console.log("version", JSON.stringify(req.httpVersion));
  console.log("method", req.method, "url", req.url);
  console.log("complete in handler", req.complete);
  // The length rather than the type: what media type a string body carries is
  // `fetch`'s decision and bun makes a different one, which
  // `examples/extensions/fetch_wire.ts` already pins against node.
  console.log("content-length", JSON.stringify(req.headers["content-length"]));

  // Told what to send, and asked back about it. Nothing has gone out yet.
  console.log("sent before", res.headersSent);
  res.setHeader("X-One", "1");
  res.setHeader("x-two", "2");
  console.log("has", res.hasHeader("X-ONE"), res.hasHeader("nope"));
  console.log("get", res.getHeader("x-one"));
  console.log("names", JSON.stringify(res.getHeaderNames()));
  console.log("headers", JSON.stringify(res.getHeaders()));
  res.removeHeader("x-one");
  console.log("after remove", JSON.stringify(res.getHeaderNames()));

  res.statusMessage = "Quite So";
  console.log("message", JSON.stringify(res.statusMessage));
  // The three-argument form, and the headers written out at the call.
  res.writeHead(201, { "x-from-head": "yes", "content-type": "text/plain" });
  console.log("sent after", res.headersSent);
  console.log("code", res.statusCode, "message", JSON.stringify(res.statusMessage));
  console.log("ended before", res.writableEnded);

  // A `data` listener as well as an `end` one, because node's request is a
  // stream that does not flow until something reads it: `end` never fires for
  // a handler that only listens for it, and the connection stalls. Everything
  // here has its body by the time a handler runs, so the listener is the shape
  // rather than the plumbing, and this is the shape node needs.
  let read = 0;
  req.on("data", (chunk) => {
    read += chunk.length;
  });
  req.on("end", () => {
    console.log("read", read);
    console.log("complete at end", req.complete);
    // A string and then bytes, which are the same body written two ways.
    res.write("part;");
    res.end(enc.encode("bytes!"));
    console.log("ended after", res.writableEnded);
  });
});

await new Promise<void>((done) => {
  server.listen(0, "127.0.0.1", () => done());
});
const addr = server.address();
const port = typeof addr === "object" && addr !== null ? addr.port : 0;
const answer = await fetch("http://127.0.0.1:" + String(port) + "/p?q=1", {
  method: "POST",
  body: "hi",
});
console.log("status", answer.status, JSON.stringify(answer.statusText));
console.log("from head", answer.headers.get("x-from-head"));
console.log("kept", answer.headers.get("x-two"));
console.log("body", JSON.stringify(await answer.text()));
server.close();

// The module's own, which describe the protocol rather than any one message.
console.log("methods", http.METHODS.length, http.METHODS[0], http.METHODS.includes("QUERY"));
console.log("maxHeaderSize", http.maxHeaderSize);
console.log("codes", http.STATUS_CODES["200"], "|", http.STATUS_CODES["418"]);
console.log("no such code", http.STATUS_CODES["299"]);

try {
  http.validateHeaderName("x y");
} catch (e) {
  console.log("bad name", e instanceof Error ? e.name : "?");
}
try {
  http.validateHeaderValue("x", "a\nb");
} catch (e) {
  console.log("bad value", e instanceof Error ? e.name : "?");
}
http.validateHeaderName("x-a");
http.validateHeaderValue("x-a", "v");
console.log("both valid");
