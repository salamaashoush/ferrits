// The Web-standard HTTP server: a handler from a request to a response.
//
// `serve` is not JavaScript and neither is `net/promises`, so no engine can run
// this file. `serve.reference.ts` beside it is the same service written against
// node's own `http` and `net`, and `just conformance` runs that one under the engine and
// requires the output to be identical.
//
// What the two files differ in is the whole argument for this shape. Here the
// handler is a function: it takes a request, answers a response, and nothing it
// touches outlives the call. There the handler is given a mutable response
// object and a request that is an event emitter, the body is assembled by a
// listener that closes over an array, and the reply is finished by a method
// call that could have happened anywhere.
//
// What is checked, in order: the method and target reach the handler, a request
// header can be read and a missing one answers `null` rather than `undefined`,
// a response header can be set, the body round-trips, two requests on one
// connection are two requests, and a request whose headers the server never
// reads still gets an answer.
//
// Then the request's own body, which is the half a POST handler needs. A body
// that arrived with its headers is read where it lies; one that did not is
// collected across as many reads as it takes, and the case that matters is the
// one that arrives in a second read, because everything else here writes its
// requests in one go. Two of the answers below are deliberately not node's and
// the reference writes them by hand: a request whose framing cannot be trusted
// is answered 400 rather than dropped, and a body larger than the cap is
// answered 413, which node has no equivalent of because node has no cap.
import { serve } from "node:http";
import { connect } from "node:net/promises";

// A server's `Request.url` is absolute, as the standard has it; these
// handlers route on the target the request line carried.
const pathOf = (req: Request) => {
  const url = new URL(req.url);
  return url.pathname + url.search;
};

const decoder = new TextDecoder();
const encoder = new TextEncoder();

// Larger than the loop's write buffer, which is what makes it worth having
// here: a response that does not fit rides out on its own rather than through
// the buffer, and answering 500 to anything over sixteen kilobytes is what
// this used to do.
let big = "0123456789abcdef";
for (let i = 0; i < 13; i++) big = big + big;

// Everything of a response that both servers agree on. The rest is theirs:
// node adds `Connection` and `Keep-Alive` headers and orders the set
// differently, and the date is a different second.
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

// A request whose body is written in pieces, with a pause between them so
// each lands in a read of its own, and optionally another request after it.
// That is what a streamed body is: a handler that sees the first piece before
// the last one has been sent.
async function exchangeStreamed(
  port: number,
  head: string,
  parts: string[],
  after?: string,
): Promise<string> {
  const c = await connect(port);
  await c.write(encoder.encode(head));
  for (const part of parts) {
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 20));
    await c.write(encoder.encode(part));
  }
  if (after !== undefined) {
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 40));
    await c.write(encoder.encode(after));
  }
  const buf = new Uint8Array(65536);
  let all = "";
  for (;;) {
    const n = await c.read(buf);
    if (n === 0) break;
    all += decoder.decode(buf.slice(0, n));
  }
  await c.close();
  return all;
}

// The same, and when the first byte of the answer arrived. Two requests where
// the second is slow is what that is for: the first answer has to come back
// without waiting for it.
//
// No half-close here, unlike `exchange`, and that is the one thing the two
// servers do not agree on: node treats a client that has said everything as a
// client that has gone away and abandons the answer it was still working on,
// and this one finishes it. The last request says `Connection: close`, so the
// server is what ends the exchange either way.
async function exchangeTimed(
  port: number,
  requests: string,
): Promise<{ first: number; text: string }> {
  const c = await connect(port);
  const start = Date.now();
  await c.write(encoder.encode(requests));
  const buf = new Uint8Array(65536);
  let first = -1;
  let all = "";
  for (;;) {
    const n = await c.read(buf);
    if (n === 0) break;
    if (first < 0) first = Date.now() - start;
    all += decoder.decode(buf.slice(0, n));
  }
  await c.close();
  return { first, text: all };
}

// One connection, one or more requests written at once, and everything read
// back until the peer is done with us.
//
// `second` is written after a pause, so what it carries lands in a read of its
// own. That is the whole point of it: a body split across two reads is a
// different path from one that arrived whole, and a client writing twice in a
// row would usually still be one read at the other end.
async function exchange(port: number, requests: string, second?: string): Promise<string> {
  const c = await connect(port);
  await c.write(encoder.encode(requests));
  if (second !== undefined) {
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 40));
    await c.write(encoder.encode(second));
  }
  await c.shutdown();
  const buf = new Uint8Array(65536);
  let all = "";
  for (;;) {
    const n = await c.read(buf);
    if (n === 0) break;
    all += decoder.decode(buf.slice(0, n));
  }
  await c.close();
  return all;
}

// Top level, with no `main` around it. That is not a stylistic choice: an
// `await` here drives the loop itself rather than parking a task on it, and a
// completion that registers a descriptor used to leave that loop waiting on
// the descriptor with the answer already settled. `pump_once` returns after
// running one now, and this is where that is held.
// An `async` handler through the same signature the synchronous one uses.
// `Awaitable<Response>` in the table is what accepts both, and the runtime is
// told nothing extra: a `Response` and a promise each carry a kind word, so the
// call site sees which came back. Everything queued behind this connection
// waits while it is out, because answers go out in the order they were asked
// for.
const slow = await serve(0, async (req: Request): Promise<Response> => {
  const seen = await Promise.resolve(req.method + " " + pathOf(req));
  return new Response("awaited " + seen);
});

const server = await serve(0, (req: Request): Response => {
  if (pathOf(req) === "/big") return new Response(big);
  console.log("handler", req.method, pathOf(req));
  console.log("  host is a string:", (req.headers.get("host") ?? "").length > 0);
  console.log("  x-thing:", req.headers.get("x-thing"));
  console.log("  absent:", req.headers.get("x-absent"));
  const res = new Response("body for " + pathOf(req));
  res.headers.set("content-type", "text/plain");
  res.headers.set("x-echo", req.method + pathOf(req));
  return res;
});
// The bodies. A handler that reads one has to be `async`, because a body is a
// promise however little there is left to wait for.
const bodies = await serve(0, async (req: Request): Promise<Response> => {
  if (pathOf(req) === "/sum") {
    const b = await req.bytes();
    let sum = 0;
    for (const v of b) sum += v;
    return new Response("sum " + b.length + " " + sum);
  }
  // A status and a header set from the init, which is the only way to answer
  // anything but 200 and the reason a handler could not before this.
  if (pathOf(req) === "/missing") {
    return new Response("nothing here", {
      status: 404,
      headers: { "content-type": "text/plain", "x-echo": "gone" },
    });
  }
  // An answer the handler makes rather than one it was given. Nothing is
  // built until the socket has taken the chunk before it, so what this costs
  // is one chunk rather than the whole body.
  if (pathOf(req) === "/generated") {
    let at = 0;
    return new Response(new ReadableStream({
      pull(c): void {
        at++;
        if (at > 3) {
          c.close();
          return;
        }
        c.enqueue(encoder.encode("line " + at + ";"));
      },
    }));
  }
  if (pathOf(req) === "/raw") {
    // A byte body, which carries no media type where a string body carries
    // `text/plain;charset=UTF-8`. That is the standard's own rule and it is
    // why `summarise` prints the type.
    const out = new Uint8Array(4);
    out[0] = 0xf0;
    out[1] = 0x9d;
    out[2] = 0x84;
    out[3] = 0x9e;
    return new Response(out);
  }
  if (pathOf(req) === "/slow") {
    await new Promise<void>((resolve) => setTimeout(() => resolve(), 300));
    return new Response("slept");
  }
  // `req.body` is a `ReadableStream`, so a handler sees the first chunk before
  // the last has been sent. `for await` is the whole of what consuming one
  // takes: it reuses the lowering written for an async generator, because from
  // the loop's side the two are the same pair.
  // The request's own body as the answer's, which is what a `Response` built
  // from a stream is for: the bytes go back out as they arrive and nothing
  // here holds more than one chunk of them. There is no length to declare, so
  // it goes out chunked.
  if (pathOf(req) === "/pipe") {
    const body = req.body;
    if (body === null) return new Response("no body");
    return new Response(body);
  }
  // The request's body through a transform and out again, which is what a
  // stream is for on a server: nothing here holds more than one chunk in
  // either direction, and the socket taking a chunk is what asks for the next.
  if (pathOf(req) === "/through") {
    const body = req.body;
    if (body === null) return new Response("no body");
    const shout = new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, c): void {
        c.enqueue(encoder.encode(decoder.decode(chunk).toUpperCase()));
      },
    });
    return new Response(body.pipeThrough(shout));
  }
  if (pathOf(req) === "/stream" || pathOf(req) === "/first") {
    const stream = req.body;
    if (stream === null) return new Response("no body");
    if (pathOf(req) === "/first") {
      // One chunk and no more. Breaking cancels the stream, which is what
      // tells the connection to stop keeping the rest; it still reads past it,
      // because a server that did not would parse the abandoned body as the
      // next request.
      for await (const chunk of stream) {
        return new Response("first " + chunk.length);
      }
      return new Response("empty");
    }
    let chunks = 0;
    let bytes = 0;
    for await (const chunk of stream) {
      chunks++;
      bytes += chunk.length;
    }
    return new Response("chunks " + chunks + " bytes " + bytes);
  }
  return new Response("echo[" + (await req.text()) + "]");
});

console.log("listening", server.port > 0);
const port = server.port;
const bodyPort = bodies.port;

// One request, closing afterwards so the read ends.
const one = await exchange(
  port,
  "GET /one HTTP/1.1\r\nHost: h\r\nX-Thing: yes\r\nConnection: close\r\n\r\n",
);
console.log("one:", summarise(one));

// Two on one connection, written together. Both have to be answered, in
// order, and the second is what a server that reads one request per wake
// would leave waiting.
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

// A request with a body, followed on the same connection by one without.
// Nothing here can hand a body to a handler yet, but the framing still has to
// account for it: a server that did not read past it would parse the body as
// the next request and lose the request after that, which is one answer where
// there should be two.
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

// The whole body arrived with the headers, which is every request a client
// wrote in one go and the one path that costs no copy at all.
console.log("body:", summarise(await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
)));

// No body at all, and a declared length of zero, which are the same thing to a
// handler that reads one.
console.log("no body:", summarise(await exchange(
  bodyPort,
  "GET /echo HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
)));
console.log("zero body:", summarise(await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
)));

// The bytes rather than the text, which is the same body read the other way.
console.log("bytes:", summarise(await exchange(
  bodyPort,
  "POST /sum HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
)));

// Chunked, which used to be answered 501. The chunk headers are decoded out of
// the buffer in place, so a chunked body that arrived whole costs no more than
// a declared one.
console.log("chunked:", summarise(await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
    + "5\r\nhello\r\n3\r\n Ho\r\n0\r\n\r\n",
)));

// Arriving in a second read, which is the path a client that pauses takes and
// the one nothing here used to walk. The headers are copied out when the first
// read ends, because the read that brings the rest is the read that overwrites
// them.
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

// A body followed by another request on the same connection, both of them read
// this time. Nothing may be lost between the two, which is what the framing is
// for.
const bothRead = await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\n\r\nhi"
    + "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 2\r\nConnection: close\r\n\r\nyo",
);
const cutBoth = bothRead.indexOf("HTTP/1.1", 1);
console.log("two bodies:", summarise(bothRead.slice(0, cutBoth)));
console.log("two bodies:", summarise(bothRead.slice(cutBoth)));

// `Expect: 100-continue`, answered before the body is waited for rather than
// after. A client that sends this is entitled to wait for permission, and one
// never given it waits until it gives up.
const continued = await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 5\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
  "hello",
);
console.log("continue:", continued.indexOf("HTTP/1.1 100 Continue\r\n\r\n") === 0);
console.log("continue:", summarise(continued.slice(continued.indexOf("\r\n\r\n") + 4)));

// ------------------------------------------------------------ a body streamed

// Three writes with a pause between them, so the handler sees three chunks
// rather than one body. Nothing above this line could tell the difference: a
// body that arrived with its headers is one chunk however it is read.
console.log("streamed:", summarise(await exchangeStreamed(
  bodyPort,
  "POST /stream HTTP/1.1\r\nHost: h\r\nContent-Length: 11\r\nConnection: close\r\n\r\n",
  ["one", "two", "three"],
)));

// A body the handler abandons after one chunk, followed on the same connection
// by another request. Node's own iterator does not read past what it abandoned
// and the connection stalls, so the reference drains it by hand; here that is
// what cancelling the stream means.
const abandoned = await exchangeStreamed(
  bodyPort,
  "POST /first HTTP/1.1\r\nHost: h\r\nContent-Length: 9\r\n\r\n",
  ["aaa", "bbb", "ccc"],
  "POST /stream HTTP/1.1\r\nHost: h\r\nContent-Length: 4\r\nConnection: close\r\n\r\nlast",
);
console.log("abandoned:", abandoned.indexOf("first 3") > 0, abandoned.indexOf("chunks 1 bytes 4") > 0);

// A consumer that stops reading stops the reads is the sentence that makes
// this a stream rather than a queue with a promise on it, and `backpressure.ts`
// is where it is checked: what it measures is a duration rather than an
// answer, and it needs a payload sized against the machine rather than against
// the protocol.

// An answer that is ready is not held behind one that is not.
//
// The answers to a batch are rendered and kept rather than sent one at a time,
// because a batch answered without parking leaves in one `send` and one
// answered a turn at a time would otherwise cost a syscall each; on a body
// that was nine tenths of the server. What makes it safe is where the holding
// stops: the loop sends what a connection is holding immediately before it
// sleeps, and a handler waiting on a timer is the loop sleeping. So the first
// answer here arrives while the second is still waiting, and the connection
// still takes as long as the slow one does.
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

// A body that goes back out as it comes in, which is the answer to a large
// answer being a large allocation. Three writes in, three chunks out, and the
// framing is chunked because a stream has no length to declare.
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

// A byte body on the way back, which is the same rule read the other way: no
// media type, because the standard gives one to a string and not to bytes.
console.log("byte response:", summarise(await exchange(
  bodyPort,
  "GET /raw HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
)));

// Framing that cannot be trusted, each on a connection of its own. Both
// framings at once is the request smuggling shape itself, one end reading the
// length and the other the chunks; a second `content-length` and a transfer
// coding that is not chunked are the same argument. Node destroys the socket
// without a word for all four, so the reference says the 400 by hand, which is
// what node's own `clientError` documentation shows.
//
// The two lengths differ here because that is the case RFC 9112 requires
// refusing and every engine does. Two that agree may be refused or folded into
// one, node refuses them and bun folds them, and this follows node.
for (const bad of [
  "POST /echo HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n",
  "POST /echo HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: gzip\r\n\r\nxx",
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\nContent-Length: 4\r\n\r\nabc",
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 3x\r\n\r\nabc",
]) {
  const answer = await exchange(bodyPort, bad);
  console.log("bad framing:", answer.indexOf("HTTP/1.1 400 Bad Request") === 0);
}

// Larger than the cap, refused on what it declared rather than after reading
// it: a client that asks to send a hundred megabytes is told no before the
// hundred megabytes arrive. Node has no cap at all, so the reference writes
// this one by hand too.
console.log("too large:", (await exchange(
  bodyPort,
  "POST /echo HTTP/1.1\r\nHost: h\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n",
)).indexOf("HTTP/1.1 413 Payload Too Large") === 0);

// A body no buffer here holds, and the connection still usable afterwards.
const huge = await exchange(
  port,
  "GET /big HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n",
);
const cut = huge.indexOf("\r\n\r\n");
console.log("big:", big.length, huge.length - cut - 4 === big.length);

// Three at once on one connection, all of them behind a handler that awaits.
const queued = await exchange(
  slow.port,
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

await bodies.close();
await slow.close();
await server.close();
console.log("closed");

export {};
