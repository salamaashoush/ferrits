// engines-only: `net/promises` is not JavaScript, so the client half of
// `net_events.ts` cannot be written here. This is the same program with both
// halves against node's own `net`.
//
// The server half is identical, because that half is node's surface already:
// `createServer`, `on("data")`, `write`, and the `end` and `close` events in
// that order. What differs is the client, which there is a socket answered by
// `connect` and read by asking, and here is one delivered by an event and
// read by a listener with a queue behind it.
//
// That difference is the argument for the split. The client below needs a
// pending-reads queue because a chunk that arrives before anything asked for
// it has nowhere else to go, and `net/promises` needs none: the socket is only
// registered with the poller while a read is outstanding.
import net from "node:net";

const enc = new TextEncoder();
const dec = new TextDecoder();

function listenOn(server: net.Server): Promise<number> {
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const a = server.address();
      resolve(typeof a === "object" && a !== null ? a.port : 0);
    });
  });
}

// A client socket read by asking, which is what `net/promises` gives for free.
interface Reader {
  socket: net.Socket;
  arrived: Buffer[];
  waiting: ((b: Buffer | null) => void)[];
  ended: boolean;
}

function connectTo(port: number): Promise<Reader> {
  return new Promise((resolve) => {
    const socket = net.connect(port, "127.0.0.1", () => resolve(r));
    const r: Reader = { socket, arrived: [], waiting: [], ended: false };
    // Node types a `data` chunk `string | Buffer`, because `setEncoding`
    // would make it the first. Nothing here calls that, so this narrows rather
    // than converts: turning it into a string would change what is measured.
    socket.on("data", (d: Buffer | string) => {
      const b = typeof d === "string" ? Buffer.from(d) : d;
      const w = r.waiting.shift();
      if (w) w(b);
      else r.arrived.push(b);
    });
    socket.on("end", () => {
      r.ended = true;
      for (const w of r.waiting.splice(0)) w(null);
    });
  });
}

async function read(r: Reader, into: Uint8Array): Promise<number> {
  const d = r.arrived.length > 0
    ? r.arrived.shift()!
    : r.ended
      ? null
      : await new Promise<Buffer | null>((resolve) => r.waiting.push(resolve));
  if (!d) return 0;
  const n = Math.min(d.length, into.length);
  for (let i = 0; i < n; i++) into[i] = d[i]!;
  return n;
}

function write(r: Reader, bytes: Uint8Array): Promise<void> {
  return new Promise((resolve) => { r.socket.write(Buffer.from(bytes), () => resolve()); });
}

async function main(): Promise<void> {
  const order: string[] = [];

  const server = net.createServer((socket) => {
    order.push("connection");
    socket.on("data", (chunk: Buffer | string) => {
      const b = typeof chunk === "string" ? Buffer.from(chunk) : chunk;
      order.push("data " + dec.decode(b));
      socket.write(b);
    });
    socket.on("end", () => { order.push("end"); });
    socket.on("close", () => { order.push("close"); });
  });

  server.on("listening", () => { order.push("listening"); });
  const port = await listenOn(server);
  console.log("port is the one the kernel gave:", port > 0);

  const client = await connectTo(port);
  await write(client, enc.encode("one"));
  const buf = new Uint8Array(64);
  const first = await read(client, buf);
  console.log("echoed:", dec.decode(buf.slice(0, first)));

  await write(client, enc.encode("two"));
  const second = await read(client, buf);
  console.log("echoed:", dec.decode(buf.slice(0, second)));

  client.socket.end();
  const last = await read(client, buf);
  console.log("after shutdown the peer sends nothing more:", last === 0);
  client.socket.destroy();
  server.close();

  console.log("order: " + order.join(", "));
}

main();
