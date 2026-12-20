// tsc-diverges: TS2307 -- `ws` is a package this compiler implements rather
// than one it resolves, node having no WebSocket server of its own, so `tsc`
// looks for it in `node_modules` and finds nothing.
// tsc-diverges: TS7006 -- and every listener parameter is then untyped, the
// server having come out of a module `tsc` could not read. Here the event set
// is the closed one `crates/ferrits/src/api/event.rs` resolves and each listener has its own
// signature.
// tsc-diverges: TS2339 -- the standard's `WebSocket` is an `EventTarget` with
// no `on`, which is true of node's global and not of this one: the same
// divergence `websocket.ts` beside this declares.
// A WebSocket server, in the shape the `ws` package has.
//
// Node has no server: `http.createServer` plus an `upgrade` listener hands a
// program a raw socket and leaves RFC 6455 to it, which is what
// `websocket.ts` beside this exercises and what the reference here writes out
// by hand. What `ws` adds on top of that is the three things a program
// actually wants, and they are what this pins.
//
//   `path`, which decides the target the server answers on. A handshake for
//     another one is refused before there is a socket, so the client's
//     `connection` never fires here.
//   `clients`, a set of the open sockets, which is how a broadcast is
//     written. It is the set itself rather than a copy: a socket that closes
//     while a program holds it is gone from it.
//   `connection`, handed the socket and the request that asked for it, in
//     that order, which is the reverse of what `upgrade` hands over.
//
// Nothing prints a port, because it is different every run. The two clients
// connect one after the other rather than at once, so that what the server
// says about its own set is in one order; what the two of them then receive
// is recorded and printed at a barrier, for the reason `websocket.ts` has
// one: which socket a broadcast reaches first is the engine's business.
import { WebSocketServer } from "ws";

const dec = new TextDecoder();
const wss = new WebSocketServer({
  port: 0,
  host: "127.0.0.1",
  path: "/chat",
  // Which of the subprotocols a client offered this server takes. Without one
  // the first is chosen, which is what `ws` does and is the wrong answer for a
  // server that speaks the second of three.
  handleProtocols: (offered) => (offered.includes("v2") ? "v2" : ""),
});

function say(s: string): void {
  console.log(s);
}

let a: WebSocket | null = null;
let b: WebSocket | null = null;
let heardA = "";
let heardB = "";

// Both ends record and one place prints, so the two lines are in the same
// order whatever order the two messages arrive in.
function bothHeard(): void {
  if (heardA === "" || heardB === "") {
    return;
  }
  say("a heard " + heardA);
  say("b heard " + heardB);
  a!.close(1000, "done");
  b!.close(1000, "done");
}

let closed = 0;
function bothClosed(): void {
  closed++;
  if (closed < 2) {
    return;
  }
  wss.close();
}

wss.on("connection", (sock, req) => {
  say("connection " + req.url + " clients=" + String(wss.clients.size));
  sock.on("message", (data) => {
    const text = dec.decode(data);
    // The broadcast, which is the whole reason `clients` is a set: every open
    // socket including the one that spoke, which is what `ws`'s own example
    // does and is what a chat room is.
    let sent = 0;
    for (const client of wss.clients) {
      client.send(text);
      sent++;
    }
    say("broadcast " + text + " to " + String(sent));
  });
});

wss.on("listening", async () => {
  const addr = wss.address();
  say("listening " + addr.address + " " + addr.family + " port>0 " + String(addr.port > 0));
  const base = "ws://127.0.0.1:" + String(addr.port);

  // A server bound to a port of its own serves nothing but upgrades, so a
  // browser pointed at it gets a sentence rather than an empty error. `ws`
  // installs a request handler saying exactly this on the server it creates.
  const page = await fetch("http://127.0.0.1:" + String(addr.port) + "/");
  say("plain request " + String(page.status) + " " + JSON.stringify(await page.text()));

  // A target this server does not answer on. `ws` compares the path up to its
  // query and answers 400 for anything else, so there is no socket and no
  // `connection` event: the only thing either end sees is that it closed.
  const wrong = new WebSocket(base + "/other");
  wrong.on("error", () => {});
  wrong.on("close", () => {
    say("wrong path refused");

    a = new WebSocket(base + "/chat?who=a", "v2");
    a.on("open", () => {
      say("a agreed on " + JSON.stringify(a!.protocol));
      // No subprotocol offered at all, so the hook is not asked and the
      // handshake carries no `Sec-WebSocket-Protocol` either way.
      b = new WebSocket(base + "/chat?who=b");
      b.on("open", () => {
        say("b agreed on " + JSON.stringify(b!.protocol));
        b!.send("hello");
      });
      b.on("message", (data) => {
        heardB = dec.decode(data);
        bothHeard();
      });
      b.on("close", () => {
        bothClosed();
      });
    });
    a.on("message", (data) => {
      heardA = dec.decode(data);
      bothHeard();
    });
    a.on("close", () => {
      bothClosed();
    });
  });
});

wss.on("close", () => {
  say("server closed");
});
export {};
