// bun-diverges: bun's `WebSocket` defaults `binaryType` to its own
// `"nodebuffer"` where node and the standard say `"blob"`. Node is the
// contract, and the line is worth printing: what a socket does with a binary
// frame before a program says anything is the default, and `MessageEvent.data`
// is a different type under each of the three names.
// engines-only: the same conversation as `websocket.ts`, with the half node
// does not have written out.
//
// Node has a `WebSocket` client and no WebSocket server, so the server here is
// a `net` socket speaking RFC 6455 by hand: the handshake is one SHA-1 and one
// base64, and the framing is a two-byte header, a length in one of three
// widths and a four-byte mask. That is the whole of what `runtime/ws.c` does
// and it is written out here so the two can be compared.
//
// Everything the client does is node's own, including reassembling the
// continuation frames the two hundred thousand byte message arrives as and
// answering the ping without being asked. The pong is what says it did.
import net from "node:net";
import crypto from "node:crypto";

const dec = new TextDecoder();
const enc = new TextEncoder();
const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

function say(s: string): void {
  console.log(s);
}

let serverCode = -1;
let clientCode = -1;
let clientReason = "";
// The port the second client connects to, recorded where the first one read
// it: nothing prints it, a bound port being different every run.
let listeningPort = 0;


function checksum(b: Uint8Array): number {
  let sum = 0;
  for (let i = 0; i < b.length; i++) {
    sum = (sum + b[i]!) % 65521;
  }
  return sum;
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
  let fragOp = 0;
  let frag: Buffer = Buffer.alloc(0);

  const send = (op: number, payload: Uint8Array): void => {
    sock.write(frame(op, payload, true));
  };

  const onFrame = (op: number, body: Buffer, fin: boolean): void => {
    if (op === 0x9) {
      send(0xa, body);
      return;
    }
    if (op === 0xa) {
      say("server pong " + dec.decode(body));
      return;
    }
    if (op === 0x8) {
      const code = body.length >= 2 ? body.readUInt16BE(0) : 1005;
      const reason = body.length > 2 ? dec.decode(body.subarray(2)) : "";
      void reason;
      serverCode = code;
      sock.end();
      bothClosed();
      return;
    }
    if (op === 0x0) {
      frag = Buffer.concat([frag, body]);
    } else {
      fragOp = op;
      frag = Buffer.from(body);
    }
    if (!fin) {
      return;
    }
    const whole = frag;
    const wasBinary = fragOp === 0x2;
    fragOp = 0;
    frag = Buffer.alloc(0);
    if (wasBinary) {
      say("server binary bytes=" + String(whole.length) + " sum=" + String(checksum(whole)));
      sock.write(frame(0x2, whole, true));
      return;
    }
    const text = dec.decode(whole);
    say("server text " + text);
    if (text === "ping me") {
      send(0x9, enc.encode("liveness"));
      send(0x1, enc.encode("pinged"));
      return;
    }
    if (text === "goodbye") {
      const reason = enc.encode("server said so");
      const body2 = Buffer.concat([Buffer.from([0x0f, 0xa2]), Buffer.from(reason)]);
      send(0x8, body2);
      return;
    }
    send(0x1, enc.encode(text.toUpperCase()));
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
      let key = "";
      let target = "";
      let protocol = "";
      const rows = head.split("\r\n");
      target = (rows[0] ?? "").split(" ")[1] ?? "";
      for (const row of rows.slice(1)) {
        const at = row.indexOf(":");
        if (at < 0) {
          continue;
        }
        const name = row.slice(0, at).trim().toLowerCase();
        const value = row.slice(at + 1).trim();
        if (name === "sec-websocket-key") {
          key = value;
        }
        if (name === "sec-websocket-protocol") {
          protocol = (value.split(",")[0] ?? "").trim();
        }
      }
      const accept = crypto.createHash("sha1").update(key + GUID).digest("base64");
      let answer =
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " +
        accept + "\r\n";
      if (protocol) {
        answer += "Sec-WebSocket-Protocol: " + protocol + "\r\n";
      }
      sock.write(answer + "\r\n");
      shaken = true;
      say("server upgrade " + target + " protocol=" + protocol);
      say("server state 1");
    }
    for (;;) {
      if (buf.length < 2) {
        return;
      }
      const fin = (buf[0]! & 0x80) !== 0;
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
      let key: Buffer = Buffer.alloc(0);
      if (masked) {
        if (buf.length < at + 4) {
          return;
        }
        key = buf.subarray(at, at + 4);
        at += 4;
      }
      if (buf.length < at + len) {
        return;
      }
      const body = Buffer.from(buf.subarray(at, at + len));
      if (masked) {
        for (let i = 0; i < body.length; i++) {
          body[i] = body[i]! ^ key[i & 3]!;
        }
      }
      buf = buf.subarray(at + len);
      onFrame(op, body, fin);
    }
  });
});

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
  say("std binaryType " + ws.binaryType);
  ws.binaryType = "arraybuffer";
  say("std binaryType " + ws.binaryType);

  ws.addEventListener("open", (ev: Event) => {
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
  ws.onmessage = (ev: MessageEvent): void => {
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
  ws.onclose = (ev: CloseEvent): void => {
    say("std " + ev.type + " " + String(ev.code) + " " + ev.reason
      + " clean=" + String(ev.wasClean));
    server.close();
  };
}

server.on("listening", () => {
  const addr = server.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  listeningPort = port;
  const ws = new WebSocket("ws://127.0.0.1:" + String(port) + "/chat", "greeting");
  ws.binaryType = "arraybuffer";
  say("client state " + String(ws.readyState));

  const big = new Uint8Array(200000);
  for (let i = 0; i < big.length; i++) {
    big[i] = i % 251;
  }
  const script = ["hello", "ping me", "goodbye"];
  let at = 0;

  ws.onopen = (): void => {
    say("client open protocol=" + ws.protocol + " state=" + String(ws.readyState));
    ws.send(big);
  };
  ws.onmessage = (ev: MessageEvent): void => {
    if (typeof ev.data === "string") {
      say("client text " + ev.data);
    } else {
      const bytes = new Uint8Array(ev.data as ArrayBuffer);
      say("client binary bytes=" + String(bytes.length) + " sum=" + String(checksum(bytes)));
    }
    if (at < script.length) {
      ws.send(script[at]!);
      at++;
    }
  };
  ws.onclose = (ev: CloseEvent): void => {
    clientCode = ev.code;
    clientReason = ev.reason;
    bothClosed();
  };
  ws.onerror = (): void => {
    say("client error");
  };
});

server.listen(0, "127.0.0.1");
export {};
