// A compressed conversation, a whole connection a turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/websocket_deflate.ts -o /tmp/t
//   /tmp/t 40 && /tmp/t 80
//
// `live=` on the last line has to be the same at both sizes.
//
// `permessage-deflate` holds a raw deflate stream per direction for the life
// of a socket, so what this measures is those going back: a connection that
// reached its terminal state with a window still open is thirty-two kilobytes
// a turn, which nothing but `live=` at two sizes would see. The window is kept
// between messages on purpose, so each turn compresses against what the last
// one left and the streams are doing real work rather than being made and
// dropped empty.
import { WebSocketServer } from "ws";

const TURNS = Number(process.argv[2] ?? "40");
const dec = new TextDecoder();
const wss = new WebSocketServer({
  port: 0,
  host: "127.0.0.1",
  perMessageDeflate: { threshold: 0 },
});
let sink = 0;
let done = 0;
let port = 0;

wss.on("connection", (sock) => {
  sink += sock.extensions.length;
  sock.on("message", (data) => {
    sink += data.length;
    sock.send(dec.decode(data).repeat(20));
  });
  sock.on("error", () => {
    sink += 1;
  });
});

function turn(): void {
  const ws = new WebSocket("ws://127.0.0.1:" + String(port) + "/room", "", {
    perMessageDeflate: true,
  });
  let seen = 0;
  ws.on("open", () => {
    sink += ws.extensions.length;
    ws.send("Hello World! ".repeat(40));
  });
  ws.on("message", (data) => {
    sink += data.length;
    seen++;
    if (seen < 2) {
      // A second message on the same pair of streams, which is what makes the
      // window worth keeping and what a turn that made one and threw it away
      // would not exercise.
      ws.send("Hello World! ".repeat(40));
      return;
    }
    ws.close(1000, "turn over");
  });
  ws.on("close", (code) => {
    sink += code;
    done++;
    if (done >= TURNS) {
      console.log("turns:", done, "sink:", sink);
      wss.close();
      return;
    }
    turn();
  });
  ws.on("error", (e) => {
    sink += e.message.length;
  });
}

wss.on("listening", () => {
  port = wss.address().port;
  turn();
});
export {};
