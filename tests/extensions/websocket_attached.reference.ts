// engines-only: the same conversation as `websocket_attached.ts`, with the
// half no engine has written out.
//
// Node has no WebSocket server and the `ws` package is not a dependency of
// this repository, so what `{ server }` does is written out here: an `upgrade`
// listener on the HTTP server the program already has, answering the handshake
// and speaking RFC 6455 on the socket it is handed. That is what `ws` is under
// its own surface, and it is why `wss.close()` can stop taking upgrades
// without taking the site down.
//
// The three options beside it are the loop below: the target and the token are
// checked before anything is answered, a frame past the bound is a close with
// 1009, and terminating is destroying the socket rather than sending anything.
import http from "node:http";
import net from "node:net";
import crypto from "node:crypto";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const PATH: string = "/socket";
const FEED: string = "/feed";
const MAX_PAYLOAD = 1024;
const dec = new TextDecoder();
const enc = new TextEncoder();

function say(s: string): void {
  console.log(s);
}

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

// One frame, unmasked, which is what a server sends.
function frame(op: number, payload: Uint8Array): Buffer {
  const n = payload.length;
  let head: number[];
  if (n < 126) {
    head = [0x80 | op, n];
  } else {
    head = [0x80 | op, 126, (n >> 8) & 0xff, n & 0xff];
  }
  return Buffer.concat([Buffer.from(head), Buffer.from(payload)]);
}

const clients = new Set<net.Socket>();
const app = http.createServer((req, res) => {
  res.end("page:" + req.url);
});

app.on("upgrade", (req, socket: net.Socket, head: Buffer) => {
  const target = req.url ?? "";
  const q = target.indexOf("?");
  const pathname = q < 0 ? target : target.slice(0, q);
  const key = String(req.headers["sec-websocket-key"] ?? "");
  const accept = crypto.createHash("sha1").update(key + GUID).digest("base64");
  const handshake =
    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " +
    accept + "\r\n\r\n";

  // The second server on the same port, which is what several attachments
  // routed by path are: the first whose path takes the handshake gets it.
  if (pathname === FEED) {
    socket.write(handshake);
    say("feed took " + target + " socket=" + String(pathname === PATH) + " feed=true");
    // A close the peer answers, which is what `sock.close(1000)` is.
    socket.write(frame(0x8, Uint8Array.from([(1000 >> 8) & 0xff, 1000 & 0xff])));
    socket.on("data", () => {
      socket.destroy();
    });
    return;
  }

  // `path` and `verifyClient`, both before anything is answered: a handshake
  // that fails either is a 400 and there is no socket to report through.
  if (pathname !== PATH || !target.includes("token=good")) {
    socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    return;
  }
  socket.write(handshake);
  clients.add(socket);
  say("connection " + target + " clients=" + String(clients.size));

  let buf = head.length > 0 ? Buffer.from(head) : Buffer.alloc(0);
  let closing = -1;
  let reported = false;

  const report = (code: number): void => {
    if (reported) {
      return;
    }
    reported = true;
    clients.delete(socket);
    serverCode = code;
    bothClosed();
  };

  socket.on("close", () => {
    report(closing < 0 ? 1006 : closing);
  });
  socket.on("error", () => {});

  const step = (): boolean => {
    if (buf.length < 2) {
      return false;
    }
    const op = buf[0]! & 0x0f;
    const masked = (buf[1]! & 0x80) !== 0;
    let len = buf[1]! & 0x7f;
    let at = 2;
    if (len === 126) {
      if (buf.length < 4) {
        return false;
      }
      len = buf.readUInt16BE(2);
      at = 4;
    } else if (len === 127) {
      if (buf.length < 10) {
        return false;
      }
      len = Number(buf.readBigUInt64BE(2));
      at = 10;
    }
    // `maxPayload`, which is a bound on what arrives from outside the program
    // and is checked before the bytes are collected rather than after.
    if (len > MAX_PAYLOAD) {
      closing = 1009;
      socket.write(frame(0x8, Uint8Array.from([(1009 >> 8) & 0xff, 1009 & 0xff])));
      buf = Buffer.alloc(0);
      return false;
    }
    if (masked) {
      if (buf.length < at + 4) {
        return false;
      }
      at += 4;
    }
    if (buf.length < at + len) {
      return false;
    }
    const mask = masked ? buf.subarray(at - 4, at) : Buffer.alloc(0);
    const body = Buffer.from(buf.subarray(at, at + len));
    if (masked) {
      for (let i = 0; i < body.length; i++) {
        body[i] = body[i]! ^ mask[i & 3]!;
      }
    }
    buf = buf.subarray(at + len);
    if (op === 0x9) {
      socket.write(frame(0xa, body));
      return true;
    }
    if (op === 0x8) {
      // The peer answering the close this end started, which is where the end
      // that started it closes the connection.
      socket.destroy();
      return false;
    }
    if (op === 0x1 || op === 0x2) {
      say("server got " + String(body.length) + " bytes, terminating");
      // `terminate`: the connection goes now and nothing is sent, so both ends
      // see 1006 because there was no code on the wire.
      closing = 1006;
      socket.destroy();
      return false;
    }
    return true;
  };

  socket.on("data", (chunk: Buffer) => {
    buf = Buffer.concat([buf, chunk]);
    while (step()) {
      // Every whole frame that arrived in this read.
    }
  });
});

app.on("listening", async () => {
  const addr = app.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  const base = "ws://127.0.0.1:" + String(port);

  const page = await fetch("http://127.0.0.1:" + String(port) + "/hello");
  say("http " + (await page.text()));

  // The other server shape, which here is a second `http.createServer`: what
  // the file beside this uses is `serve`, a handler from a request to a
  // response rather than a `request` listener, and there is no engine that
  // has one. What a program sees of the difference is nothing, which is the
  // point.
  const fifth = (): void => {
    const fast = http.createServer((req, res) => {
      res.end("served:" + req.url);
    });
    fast.on("upgrade", (req, socket: net.Socket) => {
      const target = req.url ?? "";
      if (target !== "/ws") {
        socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
      }
      const key = String(req.headers["sec-websocket-key"] ?? "");
      const accept = crypto.createHash("sha1").update(key + GUID).digest("base64");
      socket.write(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " +
          accept + "\r\n\r\n"
      );
      let buf = Buffer.alloc(0);
      socket.on("error", () => {});
      socket.on("data", (chunk: Buffer) => {
        buf = Buffer.concat([buf, chunk]);
        // Small masked frames only, which is every frame this round sends: a
        // word of text and a close.
        while (buf.length >= 6) {
          const op = buf[0]! & 0x0f;
          const len = buf[1]! & 0x7f;
          if (len > 125 || buf.length < 6 + len) {
            return;
          }
          const mask = buf.subarray(2, 6);
          const body = Buffer.from(buf.subarray(6, 6 + len));
          buf = buf.subarray(6 + len);
          for (let i = 0; i < body.length; i++) {
            body[i] = body[i]! ^ mask[i & 3]!;
          }
          if (op === 0x8) {
            // The peer's close, answered and then the connection goes: node's
            // `server.close()` waits for what is still open, so a socket left
            // here is a process that never exits.
            socket.write(frame(0x8, Uint8Array.from([0x03, 0xe8])));
            socket.destroy();
            return;
          }
          if (op === 0x1) {
            socket.write(frame(0x1, enc.encode(dec.decode(body).toUpperCase())));
          }
        }
      });
    });
    fast.on("listening", async () => {
      const a2 = fast.address();
      const p2 = a2 === null || typeof a2 === "string" ? 0 : a2.port;
      const page = await fetch("http://127.0.0.1:" + String(p2) + "/page");
      say("http " + (await page.text()));
      const ws = new WebSocket("ws://127.0.0.1:" + String(p2) + "/ws");
      ws.onopen = (): void => {
        ws.send("over serve");
      };
      ws.onerror = (): void => {};
      ws.onmessage = (ev: MessageEvent): void => {
        say("client got " + String(ev.data));
        ws.close(1000, "done");
      };
      ws.onclose = (): void => {
        fast.close();
        app.close();
      };
    });
    fast.listen(0, "127.0.0.1");
  };

  const fourth = (): void => {
    const ws = new WebSocket(base + "/feed");
    ws.onerror = (): void => {};
    ws.onclose = async (): Promise<void> => {
      say("feed client closed");
      for (const c of clients) {
        c.destroy();
      }
      clients.clear();
      const again = await fetch("http://127.0.0.1:" + String(port) + "/still-here");
      say("http " + (await again.text()) + " after the sockets closed");
      fifth();
    };
  };

  const third = (): void => {
    const ws = new WebSocket(base + "/socket?token=good");
    ws.onopen = (): void => {
      ws.send("small");
    };
    ws.onerror = (): void => {};
    ws.onclose = (e: CloseEvent): void => {
      clientCode = e.code;
      next = fourth;
      bothClosed();
    };
  };

  const second = (): void => {
    const ws = new WebSocket(base + "/socket?token=good");
    ws.onopen = (): void => {
      ws.send(new Uint8Array(4096));
    };
    ws.onerror = (): void => {};
    ws.onclose = (e: CloseEvent): void => {
      clientCode = e.code;
      next = third;
      bothClosed();
    };
  };

  const bad = new WebSocket(base + "/socket?token=bad");
  bad.onerror = (): void => {};
  bad.onclose = (): void => {
    say("refused before there was a socket");
    second();
  };
});

app.listen(0, "127.0.0.1");
export {};
