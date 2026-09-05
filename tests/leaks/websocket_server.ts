// A `WebSocketServer` and the sockets it accepts, a whole connection a turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/websocket_server.ts -o /tmp/t
//   /tmp/t 40 && /tmp/t 80
//
// `live=` on the last line has to be the same at both sizes.
//
// What is being measured is what a connection costs the server rather than
// what it costs the socket, which `examples/leaks/websocket.ts` already pins.
// Three things here are new and each is a way to leak one.
//
// The server holds a reference to every socket it accepted and the socket
// holds none back, so a socket that closes has to leave the list itself; that
// happens in `ws_finish`, on the way to the terminal state, and a socket that
// never reached one would sit on the list for the length of the program.
// `wss.clients` is read every turn, so the `Set` behind it is made and the
// entry for each socket is added and deleted rather than only linked. And the
// listener a `connection` handler registers on its socket captures that
// socket, which is the cycle the terminal state exists to break.
import { WebSocketServer } from "ws";

const TURNS = Number(process.argv[2] ?? "40");
const dec = new TextDecoder();
// `verifyClient` runs once a handshake, before there is a socket, and is
// handed the request the server is about to reuse: a reference taken around
// that call and not given back is one message a turn.
const wss = new WebSocketServer({
  port: 0,
  host: "127.0.0.1",
  path: "/room",
  verifyClient: (req) => req.url.length > 0,
});
let sink = 0;
let done = 0;
let port = 0;

wss.on("connection", (sock, req) => {
  sink += req.url.length + wss.clients.size;
  sock.subscribe("room");
  sock.on("message", (data) => {
    // Both broadcasts, so both paths out of a message are released the same
    // number of times: the walk of the set a program does, and the frame built
    // once for a room. One socket a turn, so what this measures is the sending
    // rather than the fan-out.
    for (const client of wss.clients) {
      client.send(dec.decode(data) + "!");
    }
    sink += wss.publish("room", "and again") + data.length;
  });
  sock.on("close", (code) => {
    sink += code;
  });
});

// Half the turns end with the close handshake and half with a hang-up, so both
// paths out of a socket are released the same number of times.
function stop(ws: WebSocket): void {
  if (done % 2 === 0) {
    ws.close(1000, "turn over");
    return;
  }
  ws.terminate();
}

function turn(): void {
  const ws = new WebSocket("ws://127.0.0.1:" + String(port) + "/room?turn=" + String(done));
  ws.on("open", () => {
    ws.send("turn " + String(done));
  });
  let seen = 0;
  ws.on("message", (data) => {
    sink += data.length;
    if (++seen < 2) {
      return;
    }
    stop(ws);
  });
  ws.on("close", (code) => {
    sink += code;
    done++;
    if (done >= TURNS) {
      console.log("turns:", done, "sink:", sink, "clients:", wss.clients.size);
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
