// An event stream opened and let go of again, both ends, a turn each.
//
//   ./target/release/tsllvm build --stats examples/leaks/sse.ts -o /tmp/t
//   /tmp/t 40 && /tmp/t 80
//
// `live=` on the last line has to be the same at both sizes.
//
// Each turn is a whole conversation: a `ServerSentEvents` made in the handler,
// a `Response` over its stream, an `EventSource` that reads three events out
// of it and closes. That exercises the two things here that can hold a
// reference nothing gives back.
//
// The client is a chain of promise continuations over a body that is still
// arriving, and each step holds the source and the promise it waits on; a step
// whose drop did not give both back would leak one an event. And the listeners
// a program registers on a source capture that source, which is a reference
// from it to itself: they go back when it reaches its terminal state rather
// than when a count falls, exactly as a socket's do.
import { serve } from "node:http";

const TURNS = Number(process.argv[2] ?? "40");
let sink = 0;
let done = 0;

const server = await serve(0, (req) => {
  const events = new ServerSentEvents();
  events.retry(50);
  events.send("first");
  events.send("second\nwith a newline in it", "tick", String(done));
  events.comment("a keep-alive, which dispatches nothing");
  events.send("third", "tick", String(done));
  sink += events.bufferedAmount > 0 ? 1 : 0;
  events.close();
  return events.response();
}, "127.0.0.1");

const url = "http://127.0.0.1:" + String(server.port) + "/events";

function turn(): void {
  const es = new EventSource(url);
  let seen = 0;
  es.on("open", () => {
    sink += es.readyState;
  });
  es.on("message", (data, type, id) => {
    sink += data.length + type.length + id.length;
    seen++;
    if (seen < 3) {
      return;
    }
    es.close();
    done++;
    if (done >= TURNS) {
      console.log("turns:", done, "sink:", sink);
      server.close();
      return;
    }
    turn();
  });
  es.on("error", () => {
    sink += 1;
  });
}

turn();
export {};
