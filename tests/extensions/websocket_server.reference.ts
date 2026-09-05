// engines-only: the same conversation as `websocket_server.ts`, with the half
// no engine has written out.
//
// Node has no WebSocket server and the `ws` package is not a dependency of
// this repository, so the server here is a `net` socket speaking RFC 6455 by
// hand: the handshake is one SHA-1 and one base64, and the framing is a
// two-byte header, a length in one of three widths and a four-byte mask. The
// three things `ws` adds on top of that are written out beside it, because
// they are what the file next to this is about: the path compare that refuses
// a handshake with a 400, the set of open sockets a broadcast walks, and
// handing a connection listener the socket before the request.
//
// The clients are the engine's own `WebSocket`, which node and bun both have.
import net from "node:net";
import crypto from "node:crypto";

const dec = new TextDecoder();
const enc = new TextEncoder();
const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const PATH = "/chat";

function say(s: string): void {
  console.log(s);
}

// What `wss.clients` is, kept by hand: added before the connection is
// announced and removed when the socket closes, which is the order `ws` puts
// them in.
const clients = new Set<net.Socket>();

let a: WebSocket | null = null;
let b: WebSocket | null = null;
let heardA = "";
let heardB = "";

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
  server.close();
  say("server closed");
}

// One frame, unmasked, which is what a server sends.
function frame(op: number, payload: Uint8Array, fin: boolean): Buffer {
  const n = payload.length;
  let head: number[];
  if (n < 126) {
    head = [(fin ? 0x80 : 0) | op, n];
  } else if (n <= 0xffff) {
    head = [(fin ? 0x80 : 0) | op, 126, (n >> 8) & 0xff, n & 0xff];
  } else {
    head = [(fin ? 0x80 : 0) | op, 127, 0, 0, 0, 0, (n >>> 24) & 0xff, (n >>> 16) & 0xff, (n >>> 8) & 0xff, n & 0xff];
  }
  return Buffer.concat([Buffer.from(head), Buffer.from(payload)]);
}

const server = net.createServer((sock) => {
  let buf = Buffer.alloc(0);
  let shaken = false;

  sock.on("close", () => {
    clients.delete(sock);
  });

  const onFrame = (op: number, body: Buffer): void => {
    if (op === 0x9) {
      sock.write(frame(0xa, body, true));
      return;
    }
    if (op === 0x8) {
      const code = body.length >= 2 ? body.readUInt16BE(0) : 1005;
      sock.write(frame(0x8, Buffer.from([(code >> 8) & 0xff, code & 0xff]), true));
      sock.end();
      return;
    }
    if (op !== 0x1) {
      return;
    }
    const text = dec.decode(body);
    let sent = 0;
    for (const client of clients) {
      client.write(frame(0x1, enc.encode(text), true));
      sent++;
    }
    say("broadcast " + text + " to " + String(sent));
  };

  sock.on("data", (chunk: Buffer) => {
    buf = Buffer.concat([buf, chunk]);
    if (!shaken) {
      const end = buf.indexOf("\r\n\r\n");
      if (end < 0) {
        return;
      }
      const head = buf.subarray(0, end).toString("latin1");
      buf = buf.subarray(end + 4);
      const rows = head.split("\r\n");
      const target = (rows[0] ?? "").split(" ")[1] ?? "";
      let key = "";
      let offered: string[] = [];
      for (const row of rows.slice(1)) {
        const at = row.indexOf(":");
        if (at < 0) {
          continue;
        }
        const name = row.slice(0, at).trim().toLowerCase();
        if (name === "sec-websocket-key") {
          key = row.slice(at + 1).trim();
        }
        if (name === "sec-websocket-protocol") {
          offered = row.slice(at + 1).split(",").map((p) => p.trim()).filter((p) => p !== "");
        }
      }
      // A request that is not an upgrade at all: a server bound to a port of
      // its own serves nothing else, so it says so rather than failing.
      if (key === "") {
        const body = "Upgrade Required";
        sock.end(
          "HTTP/1.1 426 Upgrade Required\r\ncontent-type: text/plain\r\ncontent-length: " +
            String(body.length) + "\r\nconnection: close\r\n\r\n" + body
        );
        return;
      }
      // The path compare, up to the query, which is what `ws`'s `path` option
      // is. Anything else is a 400 and no socket at all.
      const q = target.indexOf("?");
      const pathname = q < 0 ? target : target.slice(0, q);
      if (pathname !== PATH) {
        sock.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
      }
      const accept = crypto.createHash("sha1").update(key + GUID).digest("base64");
      // `handleProtocols`, which is asked only where the client offered
      // something and whose empty answer sends no field at all.
      const chosen = offered.length > 0 && offered.includes("v2") ? "v2" : "";
      sock.write(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " +
          accept + "\r\n" +
          (chosen === "" ? "" : "Sec-WebSocket-Protocol: " + chosen + "\r\n") + "\r\n"
      );
      shaken = true;
      clients.add(sock);
      say("connection " + target + " clients=" + String(clients.size));
    }
    for (;;) {
      if (buf.length < 2) {
        return;
      }
      const op = buf[0]! & 0x0f;
      const masked = (buf[1]! & 0x80) !== 0;
      let len = buf[1]! & 0x7f;
      let at = 2;
      if (len === 126) {
        if (buf.length < 4) {
          return;
        }
        len = buf.readUInt16BE(2);
        at = 4;
      } else if (len === 127) {
        if (buf.length < 10) {
          return;
        }
        len = Number(buf.readBigUInt64BE(2));
        at = 10;
      }
      let mask: Buffer = Buffer.alloc(0);
      if (masked) {
        if (buf.length < at + 4) {
          return;
        }
        mask = buf.subarray(at, at + 4);
        at += 4;
      }
      if (buf.length < at + len) {
        return;
      }
      const body = Buffer.from(buf.subarray(at, at + len));
      if (masked) {
        for (let i = 0; i < body.length; i++) {
          body[i] = body[i]! ^ mask[i & 3]!;
        }
      }
      buf = buf.subarray(at + len);
      onFrame(op, body);
    }
  });
});

server.on("listening", async () => {
  const addr = server.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  const family = addr === null || typeof addr === "string" ? "" : addr.family;
  const address = addr === null || typeof addr === "string" ? "" : addr.address;
  say("listening " + address + " " + family + " port>0 " + String(port > 0));
  const base = "ws://127.0.0.1:" + String(port);

  const page = await fetch("http://127.0.0.1:" + String(port) + "/");
  say("plain request " + String(page.status) + " " + JSON.stringify(await page.text()));

  const wrong = new WebSocket(base + "/other");
  wrong.onerror = (): void => {};
  wrong.onclose = (): void => {
    say("wrong path refused");

    a = new WebSocket(base + "/chat?who=a", "v2");
    a.onopen = (): void => {
      say("a agreed on " + JSON.stringify(a!.protocol));
      b = new WebSocket(base + "/chat?who=b");
      b.onopen = (): void => {
        say("b agreed on " + JSON.stringify(b!.protocol));
        b!.send("hello");
      };
      b.onmessage = (ev: MessageEvent): void => {
        heardB = String(ev.data);
        bothHeard();
      };
      b.onclose = (): void => {
        bothClosed();
      };
    };
    a.onmessage = (ev: MessageEvent): void => {
      heardA = String(ev.data);
      bothHeard();
    };
    a.onclose = (): void => {
      bothClosed();
    };
  };
});

server.listen(0, "127.0.0.1");
export {};
