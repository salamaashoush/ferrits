// WebSockets made and let go of again, which is what a server does per client.
//
//   ./target/release/ferrits build --stats tests/leaks/websocket.ts -o /tmp/t
//   /tmp/t 40 && /tmp/t 80
//
// `live=` on the last line has to be the same at both sizes.
//
// A socket holds four listener lists, a watcher, two byte runs it grows as
// frames arrive and a message it assembles out of fragments. The cycle is the
// interesting half: a listener that captures its own socket is a reference
// from the socket to itself, which is what every echo written against this
// looks like, and the lists are released when the socket reaches its terminal
// state rather than when its count falls. `tests/leaks/net_events.ts`
// measures the same rule one layer down.
//
// Each turn is a whole connection: an upgrade, a message large enough to be
// assembled out of continuation frames, a close handshake and both ends going
// away. A turn that reused one socket would measure the frames and not the
// sockets.
import http from "node:http";
import { WebSocketServer } from "ws";

const TURNS = Number(process.argv[2] ?? "40");
const dec = new TextDecoder();
const server = http.createServer();
const wss = new WebSocketServer({ server });
let sink = 0;
let done = 0;
let port = 0;

const big = new Uint8Array(200000);
for (let i = 0; i < big.length; i++) {
  big[i] = i % 251;
}

wss.on("connection", (sock, req) => {
  sink += req.url.length;
  sock.on("message", (data, binary) => {
    sink += data.length + (binary ? 1 : 0);
    sock.send(data);
  });
  sock.on("close", (code) => {
    sink += code;
  });
});

function turn(): void {
  const ws = new WebSocket("ws://127.0.0.1:" + String(port) + "/turn" + String(done));
  ws.on("open", () => {
    ws.send(big);
  });
  // Two messages a turn and then the close: the binary one comes back as
  // continuation frames and the text one as a single frame, so both opcodes
  // and both framings are released on every turn.
  let seen = 0;
  ws.on("message", (data) => {
    sink += data.length;
    seen++;
    if (seen === 1) {
      ws.send("text so the other opcode is exercised too");
      return;
    }
    ws.close(1000, "turn over");
  });
  ws.on("close", (code) => {
    sink += code;
    done++;
    if (done >= TURNS) {
      console.log("turns:", done, "sink:", sink);
      server.close();
      return;
    }
    turn();
  });
  ws.on("error", (e) => {
    sink += e.message.length;
  });
}

server.on("listening", () => {
  const addr = server.address();
  port = addr === null || typeof addr === "string" ? 0 : addr.port;
  turn();
});

server.listen(0, "127.0.0.1");
export {};
