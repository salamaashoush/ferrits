// A body read as it arrives, which is what `res.body` is for.
//
// `fetch` settles when the head has parsed and not when the body has, so a
// program holding a `Response` is holding one whose body is still coming. That
// is node's own behaviour and it is the difference between a client that can
// read a large answer and one that has to hold all of it first; the timings
// below are what say so rather than the byte counts.
//
// An extension rather than a conformance case because it needs a server that
// holds the body back, and the only way to write one is a raw socket. Under
// node the reference beside this does the same thing, so what is compared is
// the streaming and not the server.
import net from "node:net";

const enc = new TextEncoder();
// The head, then half the body, then the rest a fifth of a second later.
//
// `connection: close` and an `end` after the last write, so the exchange ends
// where the program says rather than when a keep-alive timer runs out: a
// listener on an accepted socket keeps the loop alive, and closing the server
// closes what is listening rather than what has already been accepted.
const server = net.createServer((socket) => {
  socket.on("data", () => {
    socket.write(enc.encode(
      "HTTP/1.1 200 OK\r\ncontent-length: 9\r\nconnection: close\r\n\r\nfirst",
    ));
    setTimeout(() => {
      socket.write(enc.encode("bit!"));
      socket.end();
    }, 200);
  });
});

await new Promise<void>((done) => {
  server.listen(0, "127.0.0.1", () => done());
});
const addr = server.address();
const port = addr === null || typeof addr === "string" ? 0 : addr.port;
const started = Date.now();
const late = (): boolean => Date.now() - started > 150;

const res = await fetch("http://127.0.0.1:" + String(port) + "/");
console.log("head arrived late?", late(), "status", res.status);

const body = res.body;
if (body === null) {
  console.log("no body, which a 200 with a length should not be");
} else {
  const reader = body.getReader();
  let chunks = 0;
  let bytes = 0;
  for (;;) {
    const step = await reader.read();
    const value = step.value;
    if (step.done || value === undefined) break;
    chunks++;
    bytes += value.length;
    console.log("chunk", chunks, "of", value.length, "late?", late());
  }
  console.log("chunks", chunks, "bytes", bytes);
}

// A body larger than the stream's watermark, which is what makes the reads
// stop and start again.
//
// This is the case that found the one bug in this design. The consumer pausing
// means nothing is outstanding on the request that is filling the body, so the
// request was freed, its reference to the message went with it, and freeing
// the message detached the stream from the source about to fill it. What that
// produced was not a crash but a silence: the reads stopped and nothing ever
// restarted them. `runtime/httpc.c` takes a reference for the pointer the
// message holds, and `filling` there is the note.
const big = "x".repeat(400_000);
const bulk = net.createServer((socket) => {
  socket.on("data", () => {
    socket.write(enc.encode(
      "HTTP/1.1 200 OK\r\ncontent-length: " + String(big.length) +
        "\r\nconnection: close\r\n\r\n" + big,
    ));
  });
});
await new Promise<void>((done) => {
  bulk.listen(0, "127.0.0.1", () => done());
});
const bulkAddr = bulk.address();
const bulkPort = bulkAddr === null || typeof bulkAddr === "string" ? 0 : bulkAddr.port;
const large = await fetch("http://127.0.0.1:" + String(bulkPort) + "/");
const largeBody = large.body;
if (largeBody === null) {
  console.log("no body on a response that declared one");
} else {
  const reader = largeBody.getReader();
  let chunks = 0;
  let bytes = 0;
  for (;;) {
    const step = await reader.read();
    const value = step.value;
    if (step.done || value === undefined) break;
    chunks++;
    bytes += value.length;
  }
  console.log("large bytes", bytes, "more than one chunk", chunks > 1);
}
bulk.close();
server.close();
