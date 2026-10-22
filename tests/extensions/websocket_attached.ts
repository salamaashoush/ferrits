// tsc-diverges: TS2307 -- `ws` is a package this compiler implements rather
// than one it resolves, node having no WebSocket server of its own, so `tsc`
// looks for it in `node_modules` and finds nothing.
// tsc-diverges: TS7006 -- and every listener parameter is then untyped, the
// server having come out of a module `tsc` could not read.
// tsc-diverges: TS2339 -- the standard's `WebSocket` is an `EventTarget` with
// no `on` and no `terminate`, which is true of node's global and not of this
// one.
// A WebSocket route and an HTTP route on one port, which is what a deployed
// application is.
//
// `new WebSocketServer({ server })` takes the upgrades of a server the program
// already has and binds nothing of its own, so pages and sockets share a port
// and `wss.close()` stops taking upgrades without taking the site down. That
// is the shape `ws` is used in far more often than `{ port }`, and the three
// options beside it are the ones a deployment actually sets.
//
//   `verifyClient` runs before there is a socket, so a handshake that fails it
//     is a 400 and no `connection` event. It is handed the request, which is
//     where a token, a cookie or an `authorization` field is read from.
//   `maxPayload` bounds what one message may be. A peer that sends more fails
//     the connection with 1009, which is the code the protocol reserves for
//     it, rather than deciding how much memory this process uses.
//   `terminate` is the other half of `close`: no handshake, the connection
//     goes now, and both ends see 1006 because there was no code on the wire.
import http, { serve } from "node:http";
import { WebSocketServer } from "ws";

// A server's `Request.url` is absolute, as the standard has it; these
// handlers route on the target the request line carried.
const pathOf = (req: Request) => {
  const url = new URL(req.url);
  return url.pathname + url.search;
};

const dec = new TextDecoder();

function say(s: string): void {
  console.log(s);
}

const app = http.createServer();
app.on("request", (req, res) => {
  res.end("page:" + req.url);
});

const wss = new WebSocketServer({
  server: app,
  path: "/socket",
  maxPayload: 1024,
  verifyClient: (req) => req.url.includes("token=good"),
});

// A second server on the same port, routed by its own path. This is what `ws`
// reaches `noServer` and `handleUpgrade` for, written out as an attachment
// apiece: the chain is walked in attachment order and the first whose `path`
// and `verifyClient` take the handshake gets it, so nothing has to route by
// hand and there is no `Duplex` to pass around.
const feed = new WebSocketServer({ server: app, path: "/feed" });
feed.on("connection", (sock, req) => {
  say("feed took " + req.url + " socket=" + String(wss.shouldHandle(req)) + " feed=" + String(feed.shouldHandle(req)));
  sock.close(1000, "ok");
});

// Both ends record and one place prints, so the two lines are in the same
// order whatever order the two `close` events happen in: which end observes a
// closed connection first is the engine's business and not the protocol's.
let serverCode = -1;
let clientCode = -1;
let next: (() => void) | null = null;

function bothClosed(): void {
  if (serverCode < 0 || clientCode < 0) {
    return;
  }
  say("server close " + String(serverCode));
  say("client close " + String(clientCode));
  serverCode = -1;
  clientCode = -1;
  const go = next;
  next = null;
  if (go !== null) {
    go();
  }
}

wss.on("connection", (sock, req) => {
  say("connection " + req.url + " clients=" + String(wss.clients.size));
  sock.on("message", (data) => {
    // Anything that gets here was inside the bound, so this is the third
    // round: the oversized one failed the connection before a listener saw it.
    say("server got " + String(data.length) + " bytes, terminating");
    sock.terminate();
  });
  sock.on("close", (code) => {
    serverCode = code;
    bothClosed();
  });
  sock.on("error", () => {});
});

app.on("listening", async () => {
  const addr = app.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  const base = "ws://127.0.0.1:" + String(port);

  const page = await fetch("http://127.0.0.1:" + String(port) + "/hello");
  say("http " + (await page.text()));

  // Fifth: the other server shape. `serve` takes a handler from a request to
  // a response rather than a `request` listener, and it is the faster of the
  // two here; a handshake is taken before the handler sees it either way, so
  // the same `{ server }` attaches to one.
  const fifth = async (): Promise<void> => {
    const fast = await serve(0, (req) => new Response("served:" + pathOf(req)), "127.0.0.1");
    const sock = new WebSocketServer({ server: fast, path: "/ws" });
    sock.on("connection", (s2) => {
      s2.on("message", (d) => {
        s2.send(dec.decode(d).toUpperCase());
      });
    });
    const page = await fetch("http://127.0.0.1:" + String(fast.port) + "/page");
    say("http " + (await page.text()));
    const ws = new WebSocket("ws://127.0.0.1:" + String(fast.port) + "/ws");
    ws.on("open", () => {
      ws.send("over serve");
    });
    ws.on("error", () => {});
    ws.on("message", (d) => {
      say("client got " + dec.decode(d));
      ws.close(1000, "done");
    });
    ws.on("close", async () => {
      await sock.close();
      await fast.close();
      await app.close();
    });
  };

  // Fourth: the other server on the same port, which takes it by path.
  const fourth = (): void => {
    const ws = new WebSocket(base + "/feed");
    ws.on("error", () => {});
    ws.on("close", async () => {
      say("feed client closed");
      await wss.close();
      await feed.close();
      const again = await fetch("http://127.0.0.1:" + String(port) + "/still-here");
      say("http " + (await again.text()) + " after the sockets closed");
      await fifth();
    });
  };

  // Third: a message inside the bound, which the server hangs up on.
  const third = (): void => {
    const ws = new WebSocket(base + "/socket?token=good");
    ws.on("open", () => {
      ws.send("small");
    });
    ws.on("error", () => {});
    ws.on("close", (code) => {
      clientCode = code;
      next = fourth;
      bothClosed();
    });
  };

  // Second: a message past `maxPayload`, which fails the connection with 1009.
  const second = (): void => {
    const ws = new WebSocket(base + "/socket?token=good");
    ws.on("open", () => {
      ws.send(new Uint8Array(4096));
    });
    ws.on("error", () => {});
    ws.on("close", (code) => {
      clientCode = code;
      next = third;
      bothClosed();
    });
  };

  // First: a token `verifyClient` refuses, so there is no socket at all.
  const bad = new WebSocket(base + "/socket?token=bad");
  bad.on("error", () => {});
  bad.on("close", () => {
    say("refused before there was a socket");
    second();
  });
});

app.listen(0, "127.0.0.1");
export {};
