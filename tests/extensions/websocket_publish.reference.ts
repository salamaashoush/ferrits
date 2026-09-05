// engines-only: the same conversation as `websocket_publish.ts`, with the
// rooms and the broadcast written out.
//
// Node has no WebSocket server and the `ws` package is not a dependency of
// this repository, so the server here is an `upgrade` listener speaking
// RFC 6455 by hand. The rooms are a map from a name to the sockets in it, and
// the broadcast is the loop `publish` replaces: a frame built once per socket
// rather than once for the room. What a program sees of that difference is the
// count it answers and nothing else, which is the point of pinning it here.
import http from "node:http";
import net from "node:net";
import crypto from "node:crypto";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const dec = new TextDecoder();
const enc = new TextEncoder();

function say(s: string): void {
  console.log(s);
}

// One text frame, unmasked, which is what a server sends. Everything here is
// short, so the one-byte length is the only width needed.
function frame(text: string): Buffer {
  const body = Buffer.from(enc.encode(text));
  return Buffer.concat([Buffer.from([0x81, body.length]), body]);
}

// The rooms, and every socket this server has open. `publish` walks the second
// where it was given no room.
const rooms = new Map<string, Set<net.Socket>>();
const everyone = new Set<net.Socket>();

function publish(room: string | null, text: string): number {
  const to = room === null ? everyone : rooms.get(room) ?? new Set<net.Socket>();
  const bytes = frame(text);
  let sent = 0;
  for (const sock of to) {
    sock.write(bytes);
    sent++;
  }
  return sent;
}

const app = http.createServer();

app.on("upgrade", (req, socket: net.Socket) => {
  const target = req.url ?? "";
  const key = String(req.headers["sec-websocket-key"] ?? "");
  const accept = crypto.createHash("sha1").update(key + GUID).digest("base64");
  socket.write(
    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
      "Sec-WebSocket-Accept: " + accept + "\r\n\r\n"
  );
  const room = target.includes("room=b") ? "b" : "a";
  let members = rooms.get(room);
  if (members === undefined) {
    members = new Set<net.Socket>();
    rooms.set(room, members);
  }
  members.add(socket);
  everyone.add(socket);
  say("joined " + room + ", in a: " + String(room === "a") +
      ", in b: " + String(room === "b"));

  socket.on("error", () => {});
  socket.on("data", (chunk: Buffer) => {
    // The only thing a client sends here is its close.
    if (chunk.length >= 2 && (chunk[0]! & 0x0f) === 0x8) {
      socket.write(Buffer.from([0x88, 0x02, 0x03, 0xe8]));
      socket.destroy();
    }
  });
  socket.on("close", () => {
    members!.delete(socket);
    everyone.delete(socket);
  });
});

app.on("listening", () => {
  const addr = app.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  const base = "ws://127.0.0.1:" + String(port) + "/chat";
  const made: WebSocket[] = [];
  const names = ["a1", "a2", "b1"];
  const heard: string[] = ["", "", ""];
  let open = 0;
  let count = 0;

  const report = (): void => {
    for (let i = 0; i < names.length; i++) {
      if (heard[i] !== "") {
        say(names[i] + " heard " + heard[i]);
      }
      heard[i] = "";
    }
  };

  const join = (which: number): void => {
    const room = names[which]!.startsWith("a") ? "a" : "b";
    const ws = new WebSocket(base + "?room=" + room);
    made.push(ws);
    ws.onopen = (): void => {
      open++;
      if (open < 3) {
        return;
      }
      say("to room a: " + String(publish("a", "morning")));
    };
    ws.onmessage = (ev: MessageEvent): void => {
      heard[which] = typeof ev.data === "string"
        ? ev.data
        : dec.decode(new Uint8Array(ev.data as ArrayBuffer));
      count++;
      if (count === 2) {
        report();
        say("to everybody: " + String(publish(null, "closing time")));
        return;
      }
      if (count === 5) {
        report();
        for (const c of made) {
          c.close(1000, "done");
        }
      }
    };
    ws.onerror = (): void => {};
    ws.onclose = (): void => {
      open--;
      if (open === 0) {
        app.close();
      }
    };
  };

  join(0);
  join(1);
  join(2);
});

app.listen(0, "127.0.0.1");
export {};
