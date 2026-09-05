// An echo server, which is the smallest program that needs every answer
// `runtime/probes/readiness.sh` measures.
//
// `net/promises` is not JavaScript, so no engine can run this file.
// `echo.reference.ts` beside it is the same program written against node's own
// `net`, with the accept queue, the byte counting and the end-of-stream done by
// hand out of events, and `just conformance` runs that one under the engine and requires
// the output to be identical. So the semantics are pinned against a real
// engine; what differs is the spelling.
//
// What each part is here to prove, in order:
//
//   a listener on port zero reports the port the kernel gave it, because a
//     test that hardcodes one fails on the machine where something else has it.
//   a small exchange, where the read and the write both finish inside the call
//     and nothing is ever registered.
//   a megabyte in each direction, which no socket buffer holds: the write parks
//     on EAGAIN and resumes when the descriptor says it can take more, and it
//     does that while a read on the same socket is parked in the other
//     direction. Two operations, one descriptor, two independent answers.
//   the end of the stream, which is reported only when `recv` itself answers
//     zero. kqueue reports EOF alongside a readable event with bytes still
//     unread, so a reader that believed the flag would lose the tail of every
//     response.
//   four connections at once, so that one batch of events names several
//     sockets and one of them is closed while the others are still in it.
//   a connection nobody is listening for. This is the one the two platforms
//     disagree about: kqueue calls the socket writable with EV_EOF set and
//     epoll reports EPOLLERR alone, with no writable event at all, so a
//     connect that waited only for writable would hang forever on Linux.
import { listen, connect } from "node:net/promises";

const CHUNK = 65536;
const LARGE = 1048576;
const CLIENTS = 4;

// Every byte back the way it came, until the peer's half of the stream ends.
async function echo(s: Socket): Promise<number> {
  const buf = new Uint8Array(CHUNK);
  let total = 0;
  for (;;) {
    const n = await s.read(buf);
    if (n === 0) break;
    await s.write(buf.slice(0, n));
    total += n;
  }
  await s.shutdown();
  await s.close();
  return total;
}

// One handler per connection, all of them started before any of them finishes,
// so several descriptors are registered at once.
async function serve(l: Listener, n: number): Promise<number> {
  const jobs: Promise<number>[] = [];
  for (let i = 0; i < n; i++) {
    const conn = await l.accept();
    jobs.push(echo(conn));
  }
  let total = 0;
  for (const j of jobs) total += await j;
  return total;
}

// The write half of a client, as a task of its own: a megabyte cannot go out
// before any of it comes back, so the two directions have to be in flight
// together or both sides wait for the other.
async function send(s: Socket, bytes: Uint8Array): Promise<number> {
  const n = await s.write(bytes);
  await s.shutdown();
  return n;
}

// Connect, send `size` bytes of one value, and count how many came back
// holding it. The answer is the number that survived the round trip, so a
// truncated tail and a corrupted one are both visible.
async function roundTrip(port: number, size: number, seed: number): Promise<number> {
  const c = await connect(port);
  const out = new Uint8Array(size);
  out.fill(seed);
  const writing = send(c, out);
  const back = new Uint8Array(CHUNK);
  let good = 0;
  for (;;) {
    const n = await c.read(back);
    if (n === 0) break;
    for (let i = 0; i < n; i++) good += (back[i] ?? -1) === seed ? 1 : 0;
  }
  await writing;
  await c.close();
  return good;
}

async function main(): Promise<void> {
  const server = await listen(0);
  console.log("listening", server.port > 0, server.address);
  const port = server.port;
  const serving = serve(server, 2 + CLIENTS);

  console.log("small", await roundTrip(port, 5, 104));
  console.log("large", await roundTrip(port, LARGE, 65));

  const clients: Promise<number>[] = [];
  for (let i = 0; i < CLIENTS; i++) clients.push(roundTrip(port, CHUNK, 48 + i));
  let together = 0;
  for (const c of clients) together += await c;
  console.log("concurrent", CLIENTS, together);

  try {
    await connect(1);
    console.log("refused none");
  } catch (e) {
    console.log("refused", (e as Error).message);
  }

  console.log("served", await serving);
  await server.close();
}

main();
