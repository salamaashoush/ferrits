// engines-only: `node:dgram` is declared and not built, so this compiles under
// the engines and not here. `datagrams.ts` beside it is the same program.
//
// The same UDP exchange written against node's own `dgram`, which is an
// `EventEmitter`: a datagram arrives as an event rather than as an answer to a
// question. So the receive queue below is what `socket.receive(buf)` is
// instead of, and so is the sender, which here is an `rinfo` object node builds
// beside a `Buffer` for every packet and which there is a pair of properties
// read off the socket.
//
// That is the whole difference between the two files, and it is the argument
// for the shape `datagrams.ts` uses. A queue is needed here because a datagram
// that arrives before anything asked for it has nowhere else to go: the event
// fires whether or not the program is ready, so either the packets or the
// waiters have to be held. `receive` has neither, because the socket is only
// registered with the poller while a receive is outstanding.
import dgram from "node:dgram";

// A socket, plus the two queues that stand in for one outstanding receive.
interface Sock {
  socket: dgram.Socket;
  port: number;
  // Datagrams that arrived with nobody waiting, and waiters with nothing to
  // give them yet. Only one of the two is ever non-empty.
  arrived: { data: Buffer; address: string; port: number }[];
  waiting: ((d: { data: Buffer; address: string; port: number }) => void)[];
  senderAddress: string;
  senderPort: number;
  busy: boolean;
  // A closed socket answers rather than waiting for an event that can no
  // longer arrive. `receive` has this for free, the descriptor being gone.
  closed: boolean;
}

function bindOn(): Promise<Sock> {
  return new Promise((resolve) => {
    const socket = dgram.createSocket("udp4");
    const s: Sock = {
      socket,
      port: 0,
      arrived: [],
      waiting: [],
      senderAddress: "",
      senderPort: 0,
      busy: false,
      closed: false,
    };
    socket.on("message", (data, rinfo) => {
      const d = { data, address: rinfo.address, port: rinfo.port };
      const w = s.waiting.shift();
      if (w) w(d);
      else s.arrived.push(d);
    });
    socket.bind(0, "127.0.0.1", () => {
      s.port = socket.address().port;
      resolve(s);
    });
  });
}

// The truncation the socket API does for `receive` has to be done by hand
// here, because node has already copied the whole datagram into a Buffer of
// its own by the time anything can say how much room there was.
async function receive(s: Sock, into: Uint8Array): Promise<number> {
  if (s.closed) throw new Error("socket closed");
  if (s.busy) {
    throw new Error("a socket may have one recv waiting at a time");
  }
  s.busy = true;
  const d = s.arrived.length > 0
    ? s.arrived.shift()!
    : await new Promise<{ data: Buffer; address: string; port: number }>(
        (resolve) => s.waiting.push(resolve),
      );
  s.busy = false;
  s.senderAddress = d.address;
  s.senderPort = d.port;
  const n = Math.min(d.data.length, into.length);
  for (let i = 0; i < n; i++) into[i] = d.data[i]!;
  return n;
}

function sendTo(s: Sock, bytes: Uint8Array, port: number, host: string): Promise<number> {
  return new Promise((resolve, reject) => {
    s.socket.send(Buffer.from(bytes), port, host, (err) => {
      if (err) reject(err);
      else resolve(bytes.length);
    });
  });
}

function close(s: Sock): Promise<void> {
  return new Promise((resolve) => {
    if (s.closed) return resolve();
    s.closed = true;
    s.socket.close(() => resolve());
  });
}

const enc = new TextEncoder();
const dec = new TextDecoder();

async function main(): Promise<void> {
  const server = await bindOn();
  const client = await bindOn();
  const inbox = new Uint8Array(32);

  console.log("bound", "127.0.0.1", server.port > 0, client.port > 0);

  await sendTo(client, enc.encode("first"), server.port, "127.0.0.1");
  const a = await receive(server, inbox);
  console.log("ready", a, dec.decode(inbox.slice(0, a)),
              server.senderAddress, server.senderPort === client.port);

  const waiting = receive(server, inbox);
  await sendTo(client, enc.encode("second"), server.port, "127.0.0.1");
  const b = await waiting;
  console.log("parked", b, dec.decode(inbox.slice(0, b)));

  const other = await bindOn();
  await sendTo(other, enc.encode("third"), server.port, "127.0.0.1");
  const c = await receive(server, inbox);
  console.log("sender", dec.decode(inbox.slice(0, c)),
              server.senderPort === other.port,
              server.senderPort === client.port);

  const small = new Uint8Array(4);
  await sendTo(client, enc.encode("truncate me"), server.port, "127.0.0.1");
  const d = await receive(server, small);
  console.log("truncated", d, dec.decode(small.slice(0, d)));

  await sendTo(client, new Uint8Array(0), server.port, "127.0.0.1");
  const e = await receive(server, inbox);
  console.log("empty", e);

  await sendTo(client, enc.encode("byname"), server.port, "localhost");
  const g = await receive(server, inbox);
  console.log("byname", g, dec.decode(inbox.slice(0, g)));

  try {
    await sendTo(client, enc.encode("x"), 9, "no.such.host.invalid");
    console.log("lookup resolved, which it should not have");
  } catch (err) {
    console.log("lookup", (err as Error).message);
  }

  const held = receive(server, inbox);
  try {
    await receive(server, inbox);
    console.log("a second receive was allowed, which it should not be");
  } catch (err) {
    console.log("refused", (err as Error).message.length > 0);
  }
  await sendTo(client, enc.encode("last"), server.port, "127.0.0.1");
  console.log("held", await held);

  await close(server);
  try {
    await receive(server, inbox);
    console.log("a closed socket received, which it should not have");
  } catch (err) {
    console.log("closed", (err as Error).message);
  }
  await close(server);

  await close(client);
  await close(other);
  console.log("done");
}

main();
