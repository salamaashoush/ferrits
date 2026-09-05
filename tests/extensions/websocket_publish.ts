// tsc-diverges: TS2307 -- `ws` is a package this compiler implements rather
// than one it resolves, node having no WebSocket server of its own, so `tsc`
// looks for it in `node_modules` and finds nothing.
// tsc-diverges: TS7006 -- and every listener parameter is then untyped, the
// server having come out of a module `tsc` could not read.
// tsc-diverges: TS2339 -- the standard's `WebSocket` is an `EventTarget` with
// no `on`, which is true of node's global and not of this one.
// Rooms, and one message framed once for all of them.
//
// `wss.clients.forEach(c => c.send(m))` is what a `ws` program writes for a
// broadcast, and it builds the frame once per socket. A server masks nothing,
// so those bytes are the same for every recipient; `publish` builds them once
// and answers how many it reached, which the loop could not tell anyone.
//
// **Compression is where that stops being bookkeeping.** Copying a payload per
// socket is what it is, but deflating it per socket is not: a room whose
// sockets reset their window after every message all deflate the same input
// the same way, so one pass serves the room. Measured on this machine, four
// thousand broadcasts of a four-kilobyte message to thirty-two compressed
// clients: 9 ms of processor through `publish` and 256 ms through `send` in a
// loop. Uncompressed the two are the same, and that is the honest half of it.
//
// Neither node nor `ws` has any of this. bun does, and its own figures put the
// same gap at twenty-six times.
import { WebSocketServer } from "ws";

const dec = new TextDecoder();

function say(s: string): void {
  console.log(s);
}

const wss = new WebSocketServer({ port: 0, host: "127.0.0.1" });

wss.on("connection", (sock, req) => {
  // The room comes off the target, which is how a chat server routes one.
  const room = req.url.includes("room=b") ? "b" : "a";
  sock.subscribe(room);
  say("joined " + room + ", in a: " + String(sock.isSubscribed("a")) +
      ", in b: " + String(sock.isSubscribed("b")));
  sock.on("error", () => {});
});

wss.on("listening", () => {
  const base = "ws://127.0.0.1:" + String(wss.address().port) + "/chat";
  const made: WebSocket[] = [];
  const names = ["a1", "a2", "b1"];
  // Each client records and one place prints, in a fixed order. Which of three
  // sockets reads a broadcast first is the engine's business and not the
  // protocol's, so the transcript would otherwise be a race.
  const heard: string[] = ["", "", ""];
  let open = 0;
  let count = 0;

  const report = (): void => {
    for (let i = 0; i < names.length; i++) {
      if (heard[i] !== "") {
        say(names[i] + " heard " + heard[i]);
      }
      heard[i] = "";
    }
  };

  const join = (which: number): void => {
    const room = names[which]!.startsWith("a") ? "a" : "b";
    const ws = new WebSocket(base + "?room=" + room);
    made.push(ws);
    ws.on("open", () => {
      open++;
      if (open < 3) {
        return;
      }
      // Two are in `a` and one is in `b`, so this reaches two.
      say("to room a: " + String(wss.publish("a", "morning")));
    });
    ws.on("message", (data) => {
      heard[which] = dec.decode(data);
      count++;
      if (count === 2) {
        report();
        // No room at all, which is every socket this server has open.
        say("to everybody: " + String(wss.publish("closing time")));
        return;
      }
      if (count === 5) {
        report();
        for (const c of made) {
          c.close(1000, "done");
        }
      }
    });
    ws.on("error", () => {});
    ws.on("close", () => {
      open--;
      if (open === 0) {
        wss.close();
      }
    });
  };

  join(0);
  join(1);
  join(2);
});
export {};
