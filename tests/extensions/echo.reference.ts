// engines-only: `node:net` is declared and not built, so this compiles under
// the engines and not here. `echo.ts` beside it is the same program.
//
// The same echo server written against node's own `net`, which is an
// `EventEmitter`: a connection arrives as an event rather than as an answer to
// a question, so the accept queue below is what `listener.accept()` is instead
// of. So is the byte counting, which is a handler that closes over a running
// total, and so is the end of the stream, which is an `end` event rather than
// a read that answers zero.
//
// That is the whole difference between the two files, and it is the argument
// for the shape `echo.ts` uses: every total here lives in a closure shared by
// handlers that run at times none of them chooses, and every one of them is a
// place a state machine could be left half-built.
import net from "node:net";

const CHUNK = 65536;
const LARGE = 1048576;
const CLIENTS = 4;

function listenOn(): Promise<net.Server> {
  return new Promise((resolve) => {
    const s = net.createServer();
    s.listen(0, "127.0.0.1", () => resolve(s));
  });
}

// What `listener.accept()` is instead of: connections arrive whether or not
// anything asked for one, so they queue, and a request that arrives first
// waits in the other queue.
function accepting(server: net.Server): () => Promise<net.Socket> {
  const ready: net.Socket[] = [];
  const waiting: ((s: net.Socket) => void)[] = [];
  server.on("connection", (s) => {
    const w = waiting.shift();
    if (w) w(s);
    else ready.push(s);
  });
  return () => {
    const s = ready.shift();
    if (s) return Promise.resolve(s);
    return new Promise<net.Socket>((resolve) => waiting.push(resolve));
  };
}

function echo(s: net.Socket): Promise<number> {
  return new Promise((resolve, reject) => {
    let total = 0;
    s.on("data", (c: Buffer) => {
      total += c.length;
      s.write(c);
    });
    s.on("end", () => {
      s.end();
      resolve(total);
    });
    s.on("error", reject);
  });
}

async function serve(next: () => Promise<net.Socket>, n: number): Promise<number> {
  const jobs: Promise<number>[] = [];
  for (let i = 0; i < n; i++) {
    const conn = await next();
    jobs.push(echo(conn));
  }
  let total = 0;
  for (const j of jobs) total += await j;
  return total;
}

function connectTo(port: number): Promise<net.Socket> {
  return new Promise((resolve, reject) => {
    const s = net.connect({ port, host: "127.0.0.1" });
    s.once("connect", () => {
      s.removeListener("error", reject);
      resolve(s);
    });
    s.once("error", reject);
  });
}

function send(s: net.Socket, bytes: Uint8Array): Promise<number> {
  return new Promise((resolve, reject) => {
    s.write(bytes, (err) => {
      if (err) reject(err);
      else {
        s.end();
        resolve(bytes.length);
      }
    });
  });
}

function count(s: net.Socket, seed: number): Promise<number> {
  return new Promise((resolve, reject) => {
    let good = 0;
    s.on("data", (c: Buffer) => {
      for (let i = 0; i < c.length; i++) good += (c[i] ?? -1) === seed ? 1 : 0;
    });
    s.on("end", () => resolve(good));
    s.on("error", reject);
  });
}

async function roundTrip(port: number, size: number, seed: number): Promise<number> {
  const c = await connectTo(port);
  const out = new Uint8Array(size);
  out.fill(seed);
  const counting = count(c, seed);
  const writing = send(c, out);
  const good = await counting;
  await writing;
  c.destroy();
  return good;
}

async function main(): Promise<void> {
  const server = await listenOn();
  const addr = server.address();
  const port = typeof addr === "object" && addr !== null ? addr.port : 0;
  console.log("listening", port > 0, "127.0.0.1");
  const next = accepting(server);
  const serving = serve(next, 2 + CLIENTS);

  console.log("small", await roundTrip(port, 5, 104));
  console.log("large", await roundTrip(port, LARGE, 65));

  const clients: Promise<number>[] = [];
  for (let i = 0; i < CLIENTS; i++) clients.push(roundTrip(port, CHUNK, 48 + i));
  let together = 0;
  for (const c of clients) together += await c;
  console.log("concurrent", CLIENTS, together);

  try {
    await connectTo(1);
    console.log("refused none");
  } catch (e) {
    console.log("refused", (e as Error).message);
  }

  console.log("served", await serving);
  server.close();
}

main();
