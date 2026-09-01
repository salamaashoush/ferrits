// tsc-diverges: TS2307 -- `ws` is a package this compiler implements rather
// than one it resolves, node having no WebSocket server of its own, so `tsc`
// looks for it in `node_modules` and finds nothing.
// tsc-diverges: TS7006 -- and every listener parameter is then untyped, the
// server having come out of a module `tsc` could not read.
// tsc-diverges: TS2339 -- the standard's `WebSocket` is an `EventTarget` with
// no `on`, which is true of node's global and not of this one.
// tsc-diverges: TS2554 -- and node's `WebSocket` constructor takes two
// arguments where `ws`'s takes three, the third being the options a
// certificate or an extension needs.
// `permessage-deflate`, RFC 7692, which is the one thing a WebSocket
// connection negotiates on top of the framing.
//
// It is a raw deflate stream per direction held open across messages. A
// message is deflated, flushed, and the four bytes of empty stored block a
// flush ends with are dropped; the reader appends them back. The first frame
// of a compressed message carries RSV1 and its continuations do not.
//
// What the two ends settle is four parameters, and this pins the two that
// change what goes on the wire. Keeping the window between messages is what
// makes a chat room compress well: the second copy of a sentence costs a few
// bits rather than a few dozen bytes, which is why the same message sent twice
// is smaller the second time. Turning that off gives a server back its window
// per connection and costs exactly that.
//
// The lengths below are the message as the program sees it. What the socket
// carried is not printed, because a deflate stream's exact output is the
// library's business and not the protocol's; what is pinned is that both ends
// agreed, that every message arrived whole, and which parameters were settled.
import { WebSocketServer } from "ws";

const dec = new TextDecoder();

function say(s: string): void {
  console.log(s);
}

const wss = new WebSocketServer({
  port: 0,
  host: "127.0.0.1",
  perMessageDeflate: {
    // Everything is compressed, so the size of a message is not what decides
    // whether this example exercises the extension.
    threshold: 0,
    clientNoContextTakeover: true,
    serverMaxWindowBits: 12,
  },
});

wss.on("connection", (sock) => {
  say("server settled " + JSON.stringify(sock.extensions));
  sock.on("message", (data, binary) => {
    const text = dec.decode(data);
    say("server got " + String(data.length) + " bytes, binary=" + String(binary));
    // A long, repetitive answer, which is what the window is for.
    sock.send(text.repeat(100));
  });
  sock.on("error", (e) => {
    say("server error " + e.message);
  });
});

wss.on("listening", () => {
  const url = "ws://127.0.0.1:" + String(wss.address().port) + "/deflate";
  const ws = new WebSocket(url, "", { perMessageDeflate: true });
  let round = 0;
  ws.on("open", () => {
    say("client settled " + JSON.stringify(ws.extensions));
    ws.send("Hello World! ".repeat(50));
  });
  ws.on("message", (data) => {
    round++;
    const text = dec.decode(data);
    say("client got " + String(data.length) + " bytes, round " + String(round));
    // Every byte, not merely the length: an inflate that dropped a window
    // would come back the right size and the wrong text.
    say("  intact " + String(text === "Hello World! ".repeat(50 * 100)));
    if (round === 1) {
      // The same message again. The server's window is kept, so this one is a
      // reference to what it already sent rather than the sentence again.
      ws.send("Hello World! ".repeat(50));
      return;
    }
    // Bytes rather than text, which take the other opcode through the same
    // stream.
    ws.close(1000, "done");
  });
  ws.on("error", (e) => {
    say("client error " + e.message);
  });
  ws.on("close", (code) => {
    say("client close " + String(code));
    wss.close();
  });
});
export {};
