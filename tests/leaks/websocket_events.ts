// The standard spelling of the same connection, which builds an event object
// per delivery where the `ws` spelling builds none.
//
//   ./target/release/ferrits build --stats tests/leaks/websocket_events.ts -o /tmp/t
//   /tmp/t 40 && /tmp/t 80
//
// `live=` on the last line has to be the same at both sizes.
//
// `tests/leaks/websocket.ts` measures the sockets; this measures what the
// standard surface adds on top of them. An event is built inside the emit and
// released when the walk ends, and it owns what it carries: a `MessageEvent`
// holds the string, the `ArrayBuffer` or the `Blob` its `data` answers, and a
// `CloseEvent` holds the reason. A program that reads `data` takes a reference
// of its own out of the union, which is the half a walk that only fired
// listeners would not exercise.
//
// Both binary shapes are here because `binaryType` decides between them at run
// time and each has its own release.
import http from "node:http";
import { WebSocketServer } from "ws";

const TURNS = Number(process.argv[2] ?? "40");
const server = http.createServer();
const wss = new WebSocketServer({ server });
let sink = 0;
let done = 0;
let port = 0;

wss.on("connection", (sock, req) => {
  sink += req.url.length;
  sock.on("message", (data) => {
    sock.send(data);
  });
});

function turn(): void {
  const ws = new WebSocket("ws://127.0.0.1:" + String(port) + "/turn" + String(done));
  ws.binaryType = "arraybuffer";
  ws.addEventListener("open", (ev) => {
    sink += ev.type.length;
    ws.send("text-" + String(done));
  });
  // Replaced once a turn, so the slot the standard gives an `on*` setter is
  // released rather than appended to.
  ws.onmessage = (): void => {
    sink += 1;
  };
  ws.onmessage = (ev): void => {
    const d = ev.data;
    sink += ev.origin.length + ev.lastEventId.length;
    if (typeof d === "string") {
      sink += d.length;
      ws.send(new Uint8Array([1, 2, 3, 4]));
      return;
    }
    if (d instanceof ArrayBuffer) {
      sink += d.byteLength;
      ws.binaryType = "blob";
      ws.send(new Uint8Array([5, 6, 7]));
      return;
    }
    sink += d.size;
    ws.close(1000, "turn over");
  };
  ws.onclose = (ev): void => {
    sink += ev.code + ev.reason.length + (ev.wasClean ? 1 : 0);
    done++;
    if (done >= TURNS) {
      console.log("turns:", done, "sink:", sink);
      server.close();
      return;
    }
    turn();
  };
  ws.addEventListener("error", (ev) => {
    sink += ev.message.length;
  });
}

server.on("listening", () => {
  const addr = server.address();
  port = addr === null || typeof addr === "string" ? 0 : addr.port;
  turn();
});

server.listen(0, "127.0.0.1");
export {};
