// engines-only: `node:http`'s `createServer` and `node:net` are declared and
// not built here, so this compiles under the engines and not under ferrits.
// `serve.ts` beside it is the same service.
//
// The same service written against node's own `http` and `net`, and the
// difference between the two files is the argument for the other one.
//
// Here the handler is handed a mutable response object rather than answering a
// value, so finishing a reply is a method call that could have happened
// anywhere and forgetting it is a request that hangs rather than a function
// that did not return. The request is an event emitter, so its headers are a
// plain object with the names already folded and a missing one is `undefined`
// rather than `null`. And the client half needs a promise wrapper per
// operation, because a socket answers with events rather than with values.
//
// A body is the same argument again: there it is a value a handler awaits and
// here it is a list a listener appends to, finished by an event that could
// have been anything. Two of the answers below node has no equivalent of, so
// they are written by hand, which is what a reference is for: a request whose
// framing cannot be trusted raises `clientError` and node then drops the
// socket, and node has no body cap at all.
import http from "node:http";
import net from "node:net";
import { Transform } from "node:stream";

const decoder = new TextDecoder();
const encoder = new TextEncoder();

let big = "0123456789abcdef";
for (let i = 0; i < 13; i++) big = big + big;

function summarise(raw: string): string {
  const cut = raw.indexOf("\r\n\r\n");
  const head = cut < 0 ? raw : raw.slice(0, cut);
  const body = cut < 0 ? "" : raw.slice(cut + 4);
  const lines = head.split("\r\n");
  const status = lines[0] ?? "";
  let type = "";
  let echo = "";
  for (const line of lines) {
    const lower = line.toLowerCase();
    if (lower.startsWith("content-type:")) type = line.slice(13).trim();
    if (lower.startsWith("x-echo:")) echo = line.slice(7).trim();
  }
  return status + " | " + type + " | x-echo:" + echo + " | " + body;
}

// A request whose body is written in pieces, with a pause between them so each
// lands in a read of its own, and optionally another request after it.
function exchangeStreamed(
  port: number,
  head: string,
  parts: string[],
  after?: string,
): Promise<string> {
  return new Promise((resolve, reject) => {
    const c = net.connect({ port, host: "127.0.0.1" });
    let all = "";
    c.on("connect", async () => {
      c.write(encoder.encode(head));
      for (const part of parts) {
        await new Promise<void>((done) => setTimeout(() => done(), 20));
        c.write(encoder.encode(part));
      }
      if (after !== undefined) {
        await new Promise<void>((done) => setTimeout(() => done(), 40));
        c.write(encoder.encode(after));
      }
    });
    c.on("data", (chunk: Buffer) => {
      all += decoder.decode(chunk);
    });
    c.on("end", () => resolve(all));
    c.on("error", reject);
  });
}

function exchangeTimed(
  port: number,
  requests: string,
): Promise<{ first: number; text: string }> {
  return new Promise((resolve, reject) => {
    const c = net.connect({ port, host: "127.0.0.1" });
    const start = Date.now();
    let first = -1;
    let all = "";
    // No half-close, unlike `exchange`: node abandons an answer it is still
    // working on when the client says it has finished, and the last request
    // here says `Connection: close`, so the server is what ends this.
    c.on("connect", () => {
      c.write(encoder.encode(requests));
    });
    c.on("data", (chunk: Buffer) => {
      if (first < 0) first = Date.now() - start;
      all += decoder.decode(chunk);
    });
    c.on("end", () => resolve({ first, text: all }));
    c.on("error", reject);
  });
}

function exchange(port: number, requests: string, second?: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const c = net.connect({ port, host: "127.0.0.1" });
    let all = "";
    c.on("connect", () => {
      c.write(encoder.encode(requests));
      if (second !== undefined) {
        setTimeout(() => {
          c.write(encoder.encode(second));
          c.end();
        }, 40);
        return;
      }
      c.end();
    });
    c.on("data", (chunk: Buffer) => {
      all += decoder.decode(chunk);
    });
    c.on("end", () => resolve(all));
    c.on("error", reject);
  });
}

// The same, as node spells it: the handler is `(req, res)` and being `async`
// changes nothing about how it answers, because answering is a method call
// rather than a return.
function listenSlow(): Promise<http.Server> {
  return new Promise((resolve) => {
    const s = http.createServer(async (req, res) => {
      const seen = await Promise.resolve((req.method ?? "") + " " + (req.url ?? ""));
      const body = "awaited " + seen;
      res.writeHead(200, {
        "content-type": "text/plain",
        "content-length": Buffer.byteLength(body),
      });
      res.end(body);
    });
    s.listen(0, "127.0.0.1", () => resolve(s));
  });
}

function listen(): Promise<http.Server> {
  return new Promise((resolve) => {
    const s = http.createServer((req, res) => {
      if (req.url === "/big") {
        res.writeHead(200, {
          "content-type": "text/plain",
          "content-length": Buffer.byteLength(big),
        });
        res.end(big);
        return;
      }
      console.log("handler", req.method, req.url);
      console.log("  host is a string:", (req.headers.host ?? "").length > 0);
      // Node folds header names and answers `undefined` for a missing one,
      // where the Web `Headers` answers `null`; the two are the same question
      // with different words for "no".
      console.log("  x-thing:", req.headers["x-thing"] ?? null);
      console.log("  absent:", req.headers["x-absent"] ?? null);
      const body = "body for " + req.url;
      res.writeHead(200, {
        "content-type": "text/plain",
        "content-length": Buffer.byteLength(body),
        "x-echo": (req.method ?? "") + (req.url ?? ""),
      });
      res.end(body);
    });
    s.listen(0, "127.0.0.1", () => resolve(s));
  });
}

// The bodies. A body here is neither a value nor a promise: it is whatever the
// `data` listeners managed to collect by the time `end` fired, which is why
// the cap has to be checked before any of them runs rather than after.
const MAX_BODY = 16 * 1024 * 1024;

// The routes that read the body as a stream rather than as a list. Node's
// request is already one, so `for await` reads it the same way; what it is not
// is a `ReadableStream`, so there is no `body` to take and no lock to hold.
function answer(res: http.ServerResponse, out: string): void {
  res.writeHead(200, {
    "content-type": "text/plain;charset=UTF-8",
    "content-length": Buffer.byteLength(out),
  });
  res.end(out);
}

async function streamed(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
  // What answering with the request's own body is here: node's request is a
  // stream and its response is a sink, so the pipe is the whole of it. There
  // it is a `Response` built from a `ReadableStream`, and the framing both end
  // up with is the same, because neither knows a length to declare.
  if (req.url === "/pipe") {
    req.pipe(res);
    return;
  }
  // What piping a body through a transform is here. There it is a web
  // `TransformStream` and a `Response` built from its readable half; the bytes
  // and the framing both come out the same, because neither end knows a length
  // to declare.
  if (req.url === "/through") {
    req.pipe(
      new Transform({
        transform(chunk: Buffer, _enc: BufferEncoding, done: (e?: Error | null, out?: Buffer) => void): void {
          done(null, Buffer.from(chunk.toString().toUpperCase()));
        },
      }),
    ).pipe(res);
    return;
  }
  if (req.url === "/first") {
    const first = await new Promise<Buffer>((got) => {
      req.once("data", (chunk: Buffer) => got(chunk));
    });
    // Node does not read past a body its consumer abandoned, and the
    // connection then stalls with the next request unanswered, so this drains
    // it by hand. There, that is what cancelling the stream means.
    req.resume();
    await new Promise<void>((done) => req.once("end", () => done()));
    answer(res, "first " + first.length);
    return;
  }
  let chunks = 0;
  let bytes = 0;
  for await (const chunk of req) {
    chunks++;
    bytes += (chunk as Buffer).length;
  }
  answer(res, "chunks " + chunks + " bytes " + bytes);
}

function listenBodies(): Promise<http.Server> {
  return new Promise((resolve) => {
    const s = http.createServer((req, res) => {
      const declared = Number(req.headers["content-length"] ?? "0");
      if (declared > MAX_BODY) {
        res.writeHead(413, { "content-length": "0" });
        res.end();
        return;
      }
      if (req.url === "/first" || req.url === "/stream" || req.url === "/pipe"
          || req.url === "/through") {
        void streamed(req, res);
        return;
      }
      const chunks: Buffer[] = [];
      req.on("data", (chunk: Buffer) => {
        chunks.push(chunk);
      });
      req.on("end", () => {
        const body = Buffer.concat(chunks);
        if (req.url === "/slow") {
          setTimeout(() => {
            res.writeHead(200, {
              "content-type": "text/plain;charset=UTF-8",
              "content-length": 5,
            });
            res.end("slept");
          }, 300);
          return;
        }
        if (req.url === "/sum") {
          let sum = 0;
          for (const v of body) sum += v;
          const out = "sum " + body.length + " " + sum;
          res.writeHead(200, {
            "content-type": "text/plain;charset=UTF-8",
            "content-length": Buffer.byteLength(out),
          });
          res.end(out);
          return;
        }
        if (req.url === "/generated") {
          // The same by hand: node's response is a sink, so a body a handler
          // makes is written to it a piece at a time and finished, which is
          // the chunked framing the other one gets from having no length to
          // declare.
          res.writeHead(200, {});
          for (let at = 1; at <= 3; at++) res.write("line " + at + ";");
          res.end();
          return;
        }
        if (req.url === "/missing") {
          const out = "nothing here";
          res.writeHead(404, {
            "content-type": "text/plain",
            "content-length": Buffer.byteLength(out),
            "x-echo": "gone",
          });
          res.end(out);
          return;
        }
        if (req.url === "/raw") {
          // No media type, which is what a byte body gets: the standard sets
          // one when a body is extracted from a string and nothing when it is
          // extracted from bytes.
          const out = Buffer.from([0xf0, 0x9d, 0x84, 0x9e]);
          res.writeHead(200, { "content-length": out.length });
          res.end(out);
          return;
        }
        const out = "echo[" + body.toString("utf8") + "]";
        res.writeHead(200, {
          "content-type": "text/plain;charset=UTF-8",
          "content-length": Buffer.byteLength(out),
        });
        res.end(out);
      });
    });
    // What node's own documentation shows for this event, because node itself
    // says nothing at all: the framing errors below reach here and the socket
    // is destroyed with no reply, so the reply is written here by hand.
    s.on("clientError", (err: NodeJS.ErrnoException, socket: net.Socket) => {
      if (err.code === "ECONNRESET" || !socket.writable) return;
      socket.end("HTTP/1.1 400 Bad Request\r\n\r\n");
    });
    s.listen(0, "127.0.0.1", () => resolve(s));
  });
}

// Top level, with no `main` around it. That is not a stylistic choice: an
// `await` here drives the loop itself rather than parking a task on it, and a
// completion that registers a descriptor used to leave that loop waiting on
// the descriptor with the answer already settled. `pump_once` returns after
// running one now, and this is where that is held.
const slow = await listenSlow();
const slowAddr = slow.address();
const slowPort = typeof slowAddr === "object" && slowAddr !== null ? slowAddr.port : 0;

const bodies = await listenBodies();
const bodiesAddr = bodies.address();
const bodyPort = typeof bodiesAddr === "object" && bodiesAddr !== null ? bodiesAddr.port : 0;

const server = await listen();
const addr = server.address();
const port = typeof addr === "object" && addr !== null ? addr.port : 0;
console.log("listening", port > 0);

const one = await exchange(
  port,
  "GET /one HTTP/1.1\r\nHost: h\r\nX-Thing: yes\r\nConnection: close\r\n\r\n",
);
console.log("one:", summarise(one));

const two = await exchange(
  port,
  "GET /a HTTP/1.1\r\nHost: h\r\n\r\nPOST /b HTTP/1.1\r\nHost: h\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
);
const split = two.indexOf("HTTP/1.1", 1);
console.log("two-a:", summarise(two.slice(0, split)));
console.log("two-b:", summarise(two.slice(split)));

// Something that is not a request. It has to be answered and the connection
// closed: one that is neither leaves the client waiting for a reply that is
// never coming, with the descriptor registered until it gives up.
const bad = await exchange(port, "\x01\x02 not a request\r\n\r\n");
console.log("bad-request:", bad.indexOf("HTTP/1.1 400") === 0);

// The same after a good one, where the two engines part company: node answers
// the first, raises `clientError` and destroys the socket, and this answers the
// 400 as well. RFC 9112 allows either, so what is checked is what they agree
// on: the good request keeps its answer and the connection ends.
const after = await exchange(port, "GET /fine HTTP/1.1\r\nHost: h\r\n\r\n\x01\x02 nope\r\n\r\n");
console.log("good-then-bad:", after.indexOf("HTTP/1.1 200") === 0, after.indexOf("body for /fine") > 0);

// A request with a body, followed on the same connection by one without. The
// framing has to account for the body whether or not anything reads it.
const posted = await exchange(
  port,
  "POST /p HTTP/1.1\r\nHost: h\r\nContent-Length: 5\r\n\r\nabcde"
    + "GET /q HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
);
let answers = 0;
let at = posted.indexOf("HTTP/1.1");
while (at >= 0) {
  answers++;
  at = posted.indexOf("HTTP/1.1", at + 8);
}
console.log("body-then-request:", answers);

// ------------------------------------------------------------- request bodies

console.log("body:", summarise(await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
)));

console.log("no body:", summarise(await exchange(
  bodyPort,
  "GET /echo HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
)));
console.log("zero body:", summarise(await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
)));

console.log("bytes:", summarise(await exchange(
  bodyPort,
  "POST /sum HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
)));

console.log("chunked:", summarise(await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    + "5\r\nhello\r\n3\r\n Ho\r\n0\r\n\r\n",
)));

console.log("split:", summarise(await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabc",
  "defghij",
)));
console.log("split chunked:", summarise(await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhel",
  "lo\r\n0\r\n\r\n",
)));

const bothRead = await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\n\r\nhi"
    + "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\nConnection: close\r\n\r\nyo",
);
const cutBoth = bothRead.indexOf("HTTP/1.1", 1);
console.log("two bodies:", summarise(bothRead.slice(0, cutBoth)));
console.log("two bodies:", summarise(bothRead.slice(cutBoth)));

const continued = await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 5\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
  "hello",
);
console.log("continue:", continued.indexOf("HTTP/1.1 100 Continue\r\n\r\n") === 0);
console.log("continue:", summarise(continued.slice(continued.indexOf("\r\n\r\n") + 4)));

// ------------------------------------------------------------ a body streamed

console.log("streamed:", summarise(await exchangeStreamed(
  bodyPort,
  "POST /stream HTTP/1.1\r\nHost: h\r\nContent-Length: 11\r\nConnection: close\r\n\r\n",
  ["one", "two", "three"],
)));

const abandoned = await exchangeStreamed(
  bodyPort,
  "POST /first HTTP/1.1\r\nHost: h\r\nContent-Length: 9\r\n\r\n",
  ["aaa", "bbb", "ccc"],
  "POST /stream HTTP/1.1\r\nHost: h\r\nContent-Length: 4\r\nConnection: close\r\n\r\nlast",
);
console.log("abandoned:", abandoned.indexOf("first 3") > 0, abandoned.indexOf("chunks 1 bytes 4") > 0);

// An answer that is ready is not held behind one that is not. Node sends each
// answer as the handler finishes it, which is the same observable from the
// outside and is why this reads the same here.
const started = Date.now();
const raced = await exchangeTimed(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\n\r\nhi"
    + "GET /slow HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
);
console.log("early answer:", raced.first >= 0 && raced.first < 200);
console.log("late answer:", Date.now() - started >= 250);
console.log("both answered:", raced.text.indexOf("echo[hi]") > 0, raced.text.indexOf("slept") > 0);

const generated = await exchange(
  bodyPort,
  "GET /generated HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
);
console.log("generated chunked:",
  generated.toLowerCase().indexOf("transfer-encoding: chunked") > 0);
console.log("generated:",
  generated.indexOf("line 1;") > 0,
  generated.indexOf("line 3;") > 0,
  generated.indexOf("line 4;") < 0);

console.log("init:", summarise(await exchange(
  bodyPort,
  "GET /missing HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
)));

const piped = await exchangeStreamed(
  bodyPort,
  "POST /pipe HTTP/1.1\r\nHost: h\r\nContent-Length: 11\r\n\r\n",
  ["one", "two", "three"],
  "GET /echo HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
);
// Lower-cased first, because the two spell the field differently: every
// header this server writes is lower case and node capitalises this one.
console.log("piped chunked:", piped.toLowerCase().indexOf("transfer-encoding: chunked") > 0);
console.log("piped in order:",
  piped.indexOf("one") < piped.indexOf("two"),
  piped.indexOf("two") < piped.indexOf("three"),
  piped.indexOf("0\r\n\r\n") > 0);
// The request queued behind a streamed answer is parsed once that answer has
// finished being said, and not before: the answers go out in the order they
// were asked for.
console.log("after the stream:", piped.indexOf("echo[]") > 0);

// The same body through a transform on the way out, which is the two halves of
// a stream meeting: `pipeThrough` reads the request as it arrives and the
// answer goes out chunk by chunk as the transform produces them.
const through = await exchangeStreamed(
  bodyPort,
  "POST /through HTTP/1.1\r\nHost: h\r\nContent-Length: 11\r\n\r\n",
  ["one", "two", "three"],
  "GET /echo HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
);
console.log("through chunked:",
  through.toLowerCase().indexOf("transfer-encoding: chunked") > 0);
console.log("through transformed:",
  through.indexOf("ONE") > 0,
  through.indexOf("THREE") > 0,
  through.indexOf("one\r\n") < 0,
  through.indexOf("echo[]") > 0);

console.log("byte response:", summarise(await exchange(
  bodyPort,
  "GET /raw HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
)));

for (const bad of [
  "POST /echo HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n",
  "POST /echo HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: gzip\r\n\r\nxx",
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\nContent-Length: 4\r\n\r\nabc",
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 3x\r\n\r\nabc",
]) {
  const answer = await exchange(bodyPort, bad);
  console.log("bad framing:", answer.indexOf("HTTP/1.1 400 Bad Request") === 0);
}

console.log("too large:", (await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n",
)).indexOf("HTTP/1.1 413 Payload Too Large") === 0);

const huge = await exchange(
  port,
  "GET /big HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
);
const cut = huge.indexOf("\r\n\r\n");
console.log("big:", big.length, huge.length - cut - 4 === big.length);

const queued = await exchange(
  slowPort,
  "GET /s1 HTTP/1.1\r\nHost: h\r\n\r\nGET /s2 HTTP/1.1\r\nHost: h\r\n\r\n"
    + "GET /s3 HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
);
let answered = 0;
let seek = queued.indexOf("awaited GET /s");
while (seek >= 0) {
  answered++;
  seek = queued.indexOf("awaited GET /s", seek + 1);
}
console.log("awaited:", answered, queued.indexOf("awaited GET /s1") > 0);

bodies.close();
slow.close();
server.close();
console.log("closed");

export {};
