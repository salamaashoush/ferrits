// A request served every turn, and everything it built given back.
//
//   ./target/release/ferrits build --stats tests/leaks/http.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. A server is where
// a counting mistake is worst: it is not one leak but one per request, so a
// process that would have run for a month falls over in an afternoon and the
// output says nothing at all.
//
// Five shapes, and the ones after the first are where a count can go wrong:
//
//   a handler that answers a constant, which is meant to allocate nothing per
//     request beyond the response it returns.
//   a handler that reads the request, so the method, the target and a header
//     each become a string that has to be released.
//   a handler that keeps the request past its turn, which is what makes the
//     runtime copy the slices out of the read buffer rather than borrow them.
//     That copy is the one allocation a handler can cause by accident, and it
//     has to come back too.
//   a handler that reads the body, as text and as bytes, each of which is a
//     promise and a value built per request.
//   a handler that keeps a request whose body arrived in a read of its own, so
//     the bytes were in the connection's buffer rather than the loop's and the
//     copy that detaches them is a second one.
//   a handler that reads the body as a stream, which is a counted object per
//     request and a counted chunk per read, and one that abandons the stream
//     after a chunk, which is the path where the queue is thrown away rather
//     than handed over.
//   a handler that reads it through a reader, which is a second counted object
//     holding the lock and a counted `{ value, done }` per step.
//   a handler that answers with the request's own body, so one stream is held
//     by the connection filling it and by the connection writing it out, and
//     a chunk is counted from the moment it arrives to the moment it goes.
//   a handler that makes the stream it answers with, which is a closure the
//     stream keeps and has to release, and a chunk per pull.
import { serve } from "node:http";
import { connect } from "node:net/promises";

// A server's `Request.url` is absolute, as the standard has it; these
// handlers route on the target the request line carried.
const pathOf = (req: Request) => {
  const url = new URL(req.url);
  return url.pathname + url.search;
};

const TURNS = Number(process.argv[2] ?? "200");
const encoder = new TextEncoder();

let kept: Request | undefined = undefined;
let seen = 0;

// One request, as bytes. The last one on a connection says so, which is what
// ends the exchange.
function request(path: string, body: string, last: boolean): string {
  const head = (body.length > 0 ? "POST " : "GET ") + path
    + " HTTP/1.1\r\nHost: h\r\nX-Tag: t\r\n"
    + (body.length > 0 ? "Content-Length: " + body.length + "\r\n" : "")
    + (last ? "Connection: close\r\n" : "");
  return head + "\r\n" + body;
}

// Every request of a turn on one connection, pipelined.
//
// One connection a turn rather than one a request, and that is not tidiness:
// eleven short-lived connections a turn is eleven thousand at a thousand
// turns, every one of them holding a loopback tuple for half a minute after
// it, and what comes out then is `connect EADDRNOTAVAIL` part way through. The
// run stops early, `live=` describes a different amount of work each time, and
// it reads exactly like a leak. It is not one, and this is what stops it
// looking like one.
async function exchange(port: number, requests: string): Promise<number> {
  const c = await connect(port);
  await c.write(encoder.encode(requests));
  await c.shutdown();
  const buf = new Uint8Array(4096);
  let total = 0;
  for (;;) {
    const n = await c.read(buf);
    if (n === 0) break;
    total += n;
  }
  await c.close();
  return total;
}

async function main(): Promise<void> {
  const server = await serve(0, async (req: Request): Promise<Response> => {
    seen++;
    if (pathOf(req) === "/plain") {
      // Nothing of the request is read, so nothing of it should be built.
      return new Response("ok");
    }
    if (pathOf(req) === "/read") {
      const res = new Response(req.method + " " + pathOf(req));
      res.headers.set("x-tag", req.headers.get("x-tag") ?? "none");
      return res;
    }
    if (pathOf(req) === "/text") {
      return new Response("text " + (await req.text()).length);
    }
    if (pathOf(req) === "/bytes") {
      // A `Uint8Array` over a copy of the body, and a byte response built from
      // one, so both directions are counted.
      const b = await req.bytes();
      return new Response(b);
    }
    if (pathOf(req) === "/keepbody") {
      kept = req;
      return new Response("kept " + (await req.text()).length);
    }
    if (pathOf(req) === "/made") {
      // A stream the handler makes: a counted stream, a counted closure kept
      // by it, and a counted chunk per pull, none of which anything else holds
      // once the answer has gone.
      let at = 0;
      return new Response(new ReadableStream({
        pull(c): void {
          at++;
          if (at > 2) {
            c.close();
            return;
          }
          c.enqueue(encoder.encode("made " + at));
        },
      }));
    }
    if (pathOf(req) === "/pipe") {
      // The request's body as the answer's, so the counting has to hold with
      // one stream held by two things at once: the connection filling it and
      // the connection writing it out.
      const stream = req.body;
      if (stream === null) return new Response("none");
      return new Response(stream);
    }
    if (pathOf(req) === "/reader") {
      const stream = req.body;
      if (stream === null) return new Response("none");
      // A reader is a counted object of its own and a step is a counted
      // `{ value, done }` per chunk, which is the shape `for await` does not
      // build and this one does.
      const reader = stream.getReader();
      let bytes = 0;
      for (;;) {
        const step = await reader.read();
        if (step.done) break;
        bytes += step.value === undefined ? 0 : step.value.length;
      }
      reader.releaseLock();
      return new Response("reader " + bytes);
    }
    if (pathOf(req) === "/stream" || pathOf(req) === "/abandon") {
      const stream = req.body;
      if (stream === null) return new Response("none");
      if (pathOf(req) === "/abandon") {
        // One chunk and no more, so what is left of the queue is dropped
        // rather than handed over. Both have to come back.
        for await (const chunk of stream) {
          return new Response("one " + chunk.length);
        }
        return new Response("none");
      }
      let bytes = 0;
      for await (const chunk of stream) bytes += chunk.length;
      return new Response("stream " + bytes);
    }
    // Held past the turn, which is what makes the runtime copy the bytes the
    // request was pointing at. The previous one is dropped here, so the count
    // is one held request rather than one per turn.
    kept = req;
    return new Response("held");
  });
  const port = server.port;

  const batch = request("/plain", "", false)
    + request("/read", "", false)
    + request("/keep", "", false)
    + request("/text", "a body worth reading", false)
    + request("/bytes", "and one worth counting", false)
    + request("/keepbody", "and one that outlives its turn", false)
    + request("/stream", "one the handler reads as it arrives", false)
    + request("/abandon", "and one it stops reading part way", false)
    + request("/reader", "and one it reads through a reader", false)
    + request("/pipe", "and one it hands straight back out", false)
    + request("/made", "", true);

  let bytes = 0;
  for (let i = 0; i < TURNS; i++) {
    bytes += await exchange(port, batch);
  }

  // Closing the server closes what it still has open, so what `live=` reports
  // below is what the program is holding rather than where the scheduler
  // happened to be. Without that this measured a connection the loop had not
  // got round to letting go of yet, which is not a leak and reads exactly like
  // one.
  await server.close();
  console.log(bytes > 0, seen === TURNS * 11, kept !== undefined);
}

main();
