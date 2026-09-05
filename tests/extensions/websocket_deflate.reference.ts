// engines-only: the same conversation as `websocket_deflate.ts`, with
// `permessage-deflate` written out.
//
// No engine has the extension and the `ws` package is not a dependency of this
// repository, so both halves are here over `node:zlib`, which is what `ws`
// itself uses. A raw deflate stream per direction, flushed with
// `Z_SYNC_FLUSH` at the end of each message, the four bytes of empty stored
// block a flush ends with dropped by the sender and put back by the reader,
// and RSV1 on the first frame of a compressed message.
//
// Which stream is reset between messages is the whole of what the two "no
// context takeover" parameters mean, and it is why the same sentence sent
// twice is smaller the second time where the window is kept.
import http from "node:http";
import net from "node:net";
import crypto from "node:crypto";
import zlib from "node:zlib";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const TAIL = Buffer.from([0x00, 0x00, 0xff, 0xff]);
const AGREED =
  "permessage-deflate; client_no_context_takeover; server_max_window_bits=12";
const dec = new TextDecoder();
const enc = new TextEncoder();

function say(s: string): void {
  console.log(s);
}

// One direction's stream, kept across messages unless `reset` says otherwise.
class Half {
  private z: zlib.DeflateRaw | zlib.InflateRaw;
  private deflating: boolean;
  private reset: boolean;
  // Written out rather than declared in the parameter list: node strips types
  // rather than transforming them and refuses a parameter property outright,
  // which is what `examples/extensions/class_param_props.ts` is about.
  constructor(deflating: boolean, bits: number, reset: boolean) {
    this.deflating = deflating;
    this.reset = reset;
    this.z = deflating
      ? zlib.createDeflateRaw({ windowBits: bits })
      : zlib.createInflateRaw({ windowBits: bits });
  }

  run(data: Buffer): Promise<Buffer> {
    return new Promise((resolve, reject) => {
      const parts: Buffer[] = [];
      const onData = (c: Buffer): void => {
        parts.push(c);
      };
      const onError = (e: Error): void => {
        this.z.removeListener("data", onData);
        reject(e);
      };
      this.z.on("data", onData);
      this.z.once("error", onError);
      // The reader puts back what the sender took off.
      this.z.write(this.deflating ? data : Buffer.concat([data, TAIL]));
      this.z.flush(zlib.constants.Z_SYNC_FLUSH, () => {
        this.z.removeListener("data", onData);
        this.z.removeListener("error", onError);
        let out = Buffer.concat(parts);
        // The empty stored block a flush ends with, which the wire does not
        // carry.
        if (this.deflating && out.length >= 4) {
          out = out.subarray(0, out.length - 4);
        }
        if (this.reset) {
          this.z.reset();
        }
        resolve(out);
      });
    });
  }
}

// One frame, unmasked where a server sends it and masked where a client does.
function frame(op: number, payload: Uint8Array, rsv1: boolean, mask: boolean): Buffer {
  const n = payload.length;
  const first = 0x80 | (rsv1 ? 0x40 : 0) | op;
  let head: number[];
  if (n < 126) {
    head = [first, (mask ? 0x80 : 0) | n];
  } else if (n <= 0xffff) {
    head = [first, (mask ? 0x80 : 0) | 126, (n >> 8) & 0xff, n & 0xff];
  } else {
    head = [
      first, (mask ? 0x80 : 0) | 127, 0, 0, 0, 0,
      (n >>> 24) & 0xff, (n >>> 16) & 0xff, (n >>> 8) & 0xff, n & 0xff,
    ];
  }
  const body = Buffer.from(payload);
  if (!mask) {
    return Buffer.concat([Buffer.from(head), body]);
  }
  const key = crypto.randomBytes(4);
  const out = Buffer.from(body);
  for (let i = 0; i < out.length; i++) {
    out[i] = out[i]! ^ key[i & 3]!;
  }
  return Buffer.concat([Buffer.from(head), key, out]);
}

// Whole frames out of what has arrived, answered with what is left.
//
// `Buffer<ArrayBufferLike>` rather than `Buffer`, which is what `subarray`
// answers: the default parameter is `ArrayBuffer` and a slice of a pooled
// buffer is not one.
type Bytes = Buffer<ArrayBufferLike>;
type Frame = { op: number; rsv1: boolean; body: Bytes };
function frames(buf: Bytes): { got: Frame[]; rest: Bytes } {
  const got: Frame[] = [];
  for (;;) {
    if (buf.length < 2) {
      break;
    }
    const rsv1 = (buf[0]! & 0x40) !== 0;
    const op = buf[0]! & 0x0f;
    const masked = (buf[1]! & 0x80) !== 0;
    let len = buf[1]! & 0x7f;
    let at = 2;
    if (len === 126) {
      if (buf.length < 4) {
        break;
      }
      len = buf.readUInt16BE(2);
      at = 4;
    } else if (len === 127) {
      if (buf.length < 10) {
        break;
      }
      len = Number(buf.readBigUInt64BE(2));
      at = 10;
    }
    let key: Buffer = Buffer.alloc(0);
    if (masked) {
      if (buf.length < at + 4) {
        break;
      }
      key = buf.subarray(at, at + 4);
      at += 4;
    }
    if (buf.length < at + len) {
      break;
    }
    const body = Buffer.from(buf.subarray(at, at + len));
    if (masked) {
      for (let i = 0; i < body.length; i++) {
        body[i] = body[i]! ^ key[i & 3]!;
      }
    }
    buf = buf.subarray(at + len);
    got.push({ op, rsv1, body });
  }
  return { got, rest: buf };
}

const app = http.createServer();

app.on("upgrade", (req, socket: net.Socket) => {
  const key = String(req.headers["sec-websocket-key"] ?? "");
  const accept = crypto.createHash("sha1").update(key + GUID).digest("base64");
  socket.write(
    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
      "Sec-WebSocket-Accept: " + accept + "\r\n" +
      "Sec-WebSocket-Extensions: " + AGREED + "\r\n\r\n"
  );
  say("server settled " + JSON.stringify(AGREED));

  // The server keeps its window and resets the client's, which is what the two
  // parameters above say.
  const out = new Half(true, 12, false);
  const inn = new Half(false, 15, true);
  let buf: Bytes = Buffer.alloc(0);
  let busy: Promise<void> = Promise.resolve();

  socket.on("error", () => {});
  socket.on("data", (chunk: Buffer) => {
    buf = Buffer.concat([buf, chunk]);
    const step = frames(buf);
    buf = step.rest;
    for (const f of step.got) {
      if (f.op === 0x8) {
        socket.write(frame(0x8, Uint8Array.from([0x03, 0xe8]), false, false));
        socket.destroy();
        return;
      }
      if (f.op !== 0x1 && f.op !== 0x2) {
        continue;
      }
      // One message at a time, because a stream is a sequence: two flushes in
      // flight at once would interleave and neither would inflate.
      busy = busy.then(async () => {
        const whole = f.rsv1 ? await inn.run(f.body) : f.body;
        say("server got " + String(whole.length) + " bytes, binary=" + String(f.op === 0x2));
        const reply = enc.encode(dec.decode(whole).repeat(100));
        socket.write(frame(f.op, await out.run(Buffer.from(reply)), true, false));
      });
    }
  });
});

app.on("listening", () => {
  const addr = app.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  const key = crypto.randomBytes(16).toString("base64");
  const sock = net.connect(port, "127.0.0.1", () => {
    sock.write(
      "GET /deflate HTTP/1.1\r\nHost: 127.0.0.1:" + String(port) + "\r\n" +
        "Upgrade: websocket\r\nConnection: Upgrade\r\n" +
        "Sec-WebSocket-Key: " + key + "\r\nSec-WebSocket-Version: 13\r\n" +
        "Sec-WebSocket-Extensions: permessage-deflate; client_max_window_bits\r\n\r\n"
    );
  });

  // The client's own halves, mirrored: it resets what it sends and keeps what
  // it reads.
  const out = new Half(true, 15, true);
  const inn = new Half(false, 12, false);
  let buf: Bytes = Buffer.alloc(0);
  let shaken = false;
  let round = 0;
  let busy: Promise<void> = Promise.resolve();

  const send = async (text: string): Promise<void> => {
    sock.write(frame(0x1, await out.run(Buffer.from(enc.encode(text))), true, true));
  };

  sock.on("error", () => {});
  sock.on("close", () => {
    say("client close 1000");
    app.close();
  });
  sock.on("data", (chunk: Buffer) => {
    buf = Buffer.concat([buf, chunk]);
    if (!shaken) {
      const end = buf.indexOf("\r\n\r\n");
      if (end < 0) {
        return;
      }
      const head = buf.subarray(0, end).toString("latin1");
      buf = buf.subarray(end + 4);
      shaken = true;
      const at = head.toLowerCase().indexOf("sec-websocket-extensions:");
      const line = at < 0 ? "" : head.slice(at).split("\r\n")[0] ?? "";
      say("client settled " + JSON.stringify(line.slice(line.indexOf(":") + 1).trim()));
      busy = busy.then(() => send("Hello World! ".repeat(50)));
    }
    const step = frames(buf);
    buf = step.rest;
    for (const f of step.got) {
      if (f.op !== 0x1 && f.op !== 0x2) {
        continue;
      }
      busy = busy.then(async () => {
        const whole = f.rsv1 ? await inn.run(f.body) : f.body;
        round++;
        const text = dec.decode(whole);
        say("client got " + String(whole.length) + " bytes, round " + String(round));
        say("  intact " + String(text === "Hello World! ".repeat(50 * 100)));
        if (round === 1) {
          await send("Hello World! ".repeat(50));
          return;
        }
        sock.write(frame(0x8, Uint8Array.from([0x03, 0xe8]), false, true));
      });
    }
  });
});

app.listen(0, "127.0.0.1");
export {};
