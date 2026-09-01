// tsc-diverges: TS2339 -- `@types/node` types an `upgrade` listener's second
// argument a `Duplex`, node having no WebSocket server, and its `WebSocket`
// global an `EventTarget` with no `on`. Both are true of node and neither is
// true here: the socket a program is handed is a `WebSocket` and its events
// are the closed set `src/api/event.rs` resolves.
// tsc-diverges: TS2551 -- the same thing, where `tsc` finds a near miss on the
// `Duplex` it thought this was.
// tsc-diverges: TS7006 -- and a listener parameter with no type, for the same
// reason: `Duplex.on` takes `(...args: any[])` there and the event set here
// gives every listener its own signature.
// WebSockets, RFC 6455, both ends in one program.
//
// The server is `node:http`'s with an `upgrade` listener, which is the path
// that did not exist: a request carrying `Upgrade: websocket` stops being an
// HTTP request and hands its descriptor, its record layer and whatever was
// read past it to the socket that now owns them. The client is the `WebSocket`
// node has had as a global since 22.
//
// The transcript is what is pinned. Every line is something a conforming peer
// must do: the handshake proves the key, a text frame and a binary frame are
// different things on the wire, a message larger than the threshold goes as
// continuation frames and arrives as one message, a ping is answered without
// the program being asked, and a close is a handshake rather than a hang-up.
//
// Nothing here prints a port, because it is different every run, and the ping
// is observed through the pong it produces rather than through the `ping`
// event: node's own client has no way to be told one arrived, and the
// reference beside this file is written against that client.
import http from "node:http";

const dec = new TextDecoder();
const enc = new TextEncoder();
const server = http.createServer();

function say(s: string): void {
  console.log(s);
}

let serverCode = -1;
let clientCode = -1;
let clientReason = "";

// Both ends record and one place prints, so the two lines are in the same
// order whatever order the two events happen in. They are not the same order
// under every engine: an end that answers a close fires its event when the
// connection is closed, and how soon that is observed is the engine's.
function bothClosed(): void {
  if (serverCode < 0 || clientCode < 0) {
    return;
  }
  say("server close " + String(serverCode));
  say("client close " + String(clientCode) + " " + clientReason);
  server.close();
}


server.on("upgrade", (req, sock) => {
  say("server upgrade " + req.url + " protocol=" + sock.protocol);
  say("server state " + String(sock.readyState));
  sock.on("message", (data, binary) => {
    if (binary) {
      // A checksum rather than the bytes, so the line is the same length
      // whatever the message was.
      let sum = 0;
      for (let i = 0; i < data.length; i++) {
        sum = (sum + data[i]!) % 65521;
      }
      say("server binary bytes=" + String(data.length) + " sum=" + String(sum));
      sock.send(data);
      return;
    }
    const text = dec.decode(data);
    say("server text " + text);
    if (text === "ping me") {
      sock.ping(enc.encode("liveness"));
      sock.send("pinged");
      return;
    }
    if (text === "goodbye") {
      sock.close(4002, "server said so");
      return;
    }
    sock.send(text.toUpperCase());
  });
  sock.on("pong", (payload) => {
    say("server pong " + dec.decode(payload));
  });
  sock.on("close", (code) => {
    // The code only. A close frame answering one carries the code and no
    // reason, which is what node's client sends and what the standard allows,
    // so the reason is checked where it is sent rather than where it is
    // echoed: the client's line below is the one that reads it back.
    serverCode = code;
    bothClosed();
  });
  sock.on("error", (e) => {
    say("server error " + e.message);
  });
});

server.on("listening", () => {
  const addr = server.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  const ws = new WebSocket("ws://127.0.0.1:" + String(port) + "/chat", "greeting");
  say("client state " + String(ws.readyState));

  // Two hundred thousand bytes, which is past the threshold above which a
  // message goes as continuation frames and past the sixteen-bit length width
  // in every one of them.
  const big = new Uint8Array(200000);
  for (let i = 0; i < big.length; i++) {
    big[i] = i % 251;
  }

  const script = ["hello", "ping me", "goodbye"];
  let at = 0;

  ws.on("open", () => {
    say("client open protocol=" + ws.protocol + " state=" + String(ws.readyState));
    ws.send(big);
  });
  ws.on("message", (data, binary) => {
    if (binary) {
      let sum = 0;
      for (let i = 0; i < data.length; i++) {
        sum = (sum + data[i]!) % 65521;
      }
      say("client binary bytes=" + String(data.length) + " sum=" + String(sum));
    } else {
      say("client text " + dec.decode(data));
    }
    if (at < script.length) {
      ws.send(script[at]!);
      at++;
    }
  });
  ws.on("close", (code, reason) => {
    clientCode = code;
    clientReason = reason;
    bothClosed();
  });
  ws.on("error", (e) => {
    say("client error " + e.message);
  });
});

server.listen(0, "127.0.0.1");
export {};
