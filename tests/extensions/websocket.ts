// tsc-diverges: TS2307 -- `ws` is a package this compiler implements rather
// than one it resolves, node having no WebSocket server of its own, so `tsc`
// looks for it in `node_modules` and finds nothing.
// tsc-diverges: TS7006 -- and every listener parameter is then untyped, the
// server having come out of a module `tsc` could not read.
// tsc-diverges: TS2339 -- node's `WebSocket` global is an `EventTarget` with no
// `on`, which is true of node's and not of this one.
// tsc-diverges: TS2551 -- the same thing, where `tsc` finds a near miss on the
// `EventTarget` it thought this was.
// WebSockets, RFC 6455, both ends in one program.
//
// The server is `node:http`'s with `ws`'s `WebSocketServer` over it, which is
// the path a deployed program takes: a request carrying `Upgrade: websocket`
// stops being an HTTP request and hands its descriptor, its record layer and
// whatever was read past it to the socket that now owns them. The client is
// the `WebSocket` node has had as a global since 22.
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
import { WebSocketServer } from "ws";

const dec = new TextDecoder();
const enc = new TextEncoder();
const server = http.createServer();

function say(s: string): void {
  console.log(s);
}

let serverCode = -1;
let clientCode = -1;
let clientReason = "";
// The port the second client connects to, recorded where the first one read
// it: nothing prints it, a bound port being different every run.
let listeningPort = 0;

// Both ends record and one place prints, so the two lines are in the same
// order whatever order the two events happen in. They are not the same order
// under every engine: an end that answers a close fires its event when the
// connection is closed, and how soon that is observed is the engine's.
let firstConversationDone = false;
function bothClosed(): void {
  if (serverCode < 0 || clientCode < 0 || firstConversationDone) {
    return;
  }
  firstConversationDone = true;
  say("server close " + String(serverCode));
  say("client close " + String(clientCode) + " " + clientReason);
  standardClient(listeningPort);
}

// The standard spelling of the same socket, which is what node's own
// `WebSocket` global has and `ws`'s does not: `addEventListener`, the `on*`
// setters, and a `MessageEvent` whose `data` is `string | ArrayBuffer | Blob`.
// The client above is the `ws` spelling of the same four events. Both reach
// one listener list per event, so a program may write either and a program
// that writes both runs them in the order it registered them.
//
// It runs after the first conversation rather than beside it, because which
// of two sockets reads a frame first is the engine's business and a
// transcript across both would be a race.
function standardClient(port: number): void {
  const ws = new WebSocket("ws://127.0.0.1:" + String(port) + "/std");
  // The value it is set to rather than the default it had. Node's default is
  // `"blob"`, which is what this implements and what `crates/ferrits/src/api/ws.rs` records;
  // bun's is its own `"nodebuffer"`, and a line both engines have to agree on
  // cannot carry a value they disagree about.
  ws.binaryType = "arraybuffer";
  say("std binaryType " + ws.binaryType);

  ws.addEventListener("open", (ev) => {
    say("std " + ev.type + " bubbles=" + String(ev.bubbles)
      + " cancelable=" + String(ev.cancelable));
    ws.send("hello");
  });
  // Registered and taken off again: `removeEventListener` matches by function
  // identity, so this one never runs and the one above still does.
  const ignored = (ev: Event): void => {
    say("std this listener was removed " + ev.type);
  };
  ws.addEventListener("open", ignored);
  ws.removeEventListener("open", ignored);

  // Assigned twice, which the standard makes one slot rather than two
  // registrations: the second assignment replaces the first, so a message is
  // delivered once.
  ws.onmessage = (): void => {
    say("std this handler was replaced");
  };
  ws.onmessage = (ev): void => {
    const d = ev.data;
    if (typeof d === "string") {
      say("std text " + d
        + " origin=" + String(ev.origin.startsWith("ws://127.0.0.1:"))
        + " id=" + JSON.stringify(ev.lastEventId));
      ws.send(new Uint8Array([1, 2, 3, 4]));
      return;
    }
    if (d instanceof ArrayBuffer) {
      say("std arraybuffer " + String(d.byteLength));
      // The other binary shape, which is the socket's property rather than
      // the message's: the same bytes arrive as a `Blob` from here on.
      ws.binaryType = "blob";
      ws.send(new Uint8Array([5, 6, 7, 8, 9]));
      return;
    }
    say("std blob " + String(d.size));
    ws.send("goodbye");
  };
  ws.onclose = (ev): void => {
    say("std " + ev.type + " " + String(ev.code) + " " + ev.reason
      + " clean=" + String(ev.wasClean));
    server.close();
  };
}


const wss = new WebSocketServer({ server });
wss.on("connection", (sock, req) => {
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
  listeningPort = port;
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
