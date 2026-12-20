// tsc-diverges: TS2304 -- `ServerSentEvents` is a name this compiler has and
// no engine does: node has no server side of this format at all, and its
// `EventSource` is behind `--experimental-eventsource` in node 26.
// tsc-diverges: TS2554 -- and `EventSource`'s `message` listener takes the
// data, the name the server chose and the id it carried, where the standard
// hands one `MessageEvent` holding the three. `tsc` sees the standard's arity.
// tsc-diverges: TS2339 -- `EventSource` there is an `EventTarget` with no
// `on`, which is true of a browser's and of node's flagged one, and not of
// this one: the event set here is the closed three `crates/ferrits/src/api/event.rs`
// resolves.
// Server-sent events, both ends in one program.
//
// `text/event-stream` is a stream of bytes with a framing on it, and both
// halves of that were already here: the stream is the one a `Response` body
// has been since the server was written, and the client's transport is
// `fetch`. What this pins is the framing and what a client does with it.
//
// Every line below is something the format requires. A `data` value carrying a
// newline is two `data:` lines and arrives as one string with the newline
// still in it, which is the rule a program writing this by hand gets wrong. A
// comment dispatches nothing. An `id` outlives the event that set it and the
// connection that carried it, and goes back out as `Last-Event-ID` when the
// client reconnects. And `retry` is what decides how long that takes.
//
// The server ends the stream after the first batch, which is what makes the
// reconnect happen at a fixed point rather than after a timeout: the client
// sees the stream end, says so through `error`, waits the fifty milliseconds
// it was told, and asks again carrying the last id it saw.
import { serve } from "node:http";

function say(s: string): void {
  console.log(s);
}

let round = 0;
const server = await serve(0, (req) => {
  round++;
  const resumed = req.headers.get("last-event-id");
  const events = new ServerSentEvents();
  if (round === 1) {
    events.retry(50);
    events.send("plain");
    events.send("one\ntwo", "tick", "7");
    events.comment("a keep-alive, which dispatches nothing");
  } else {
    events.send("resumed after " + (resumed === null ? "nothing" : resumed), "tick", "8");
  }
  events.close();
  return events.response();
}, "127.0.0.1");

const es = new EventSource("http://127.0.0.1:" + String(server.port) + "/events");
say("state " + String(es.readyState));

let seen = 0;
es.on("open", () => {
  say("open " + String(es.readyState));
});
es.on("message", (data, type, id) => {
  say("message " + JSON.stringify(data) + " type=" + type + " id=" + JSON.stringify(id));
  seen++;
  if (seen === 3) {
    es.close();
    say("closed " + String(es.readyState));
    server.close();
  }
});
es.on("error", () => {
  say("dropped, state " + String(es.readyState) + " lastEventId " + JSON.stringify(es.lastEventId));
});
export {};
