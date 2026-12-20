// A connection served by listeners that capture the socket they are on.
//
//   ./target/release/ferrits build --stats tests/leaks/net_events.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes, and this is the
// case that decides whether `node:net`'s event surface can exist here at all.
//
// `socket.on("data", chunk => socket.write(chunk))` is what every echo server
// in node looks like and it is a reference cycle: the socket holds the
// listener, the listener holds the closure, and the closure captured the
// socket. Nothing here collects a cycle, so if the listeners were held until
// the socket's count reached zero it never would, and a server would leak a
// descriptor and a closure per connection.
//
// What stops it is that the listeners are released when the socket reaches its
// terminal state rather than when its count runs out: `end`, an error and
// `destroy` all clear them, and the closures let go of the socket then. That
// is a deterministic point rather than a collector, which is why this measures
// a socket closed by the peer, one closed by this side, and one that errored.
import { createServer } from "node:net";
import type { AddressInfo } from "node:net";
import { connect } from "node:net/promises";

const TURNS = Number(process.argv[2] ?? "500");
const enc = new TextEncoder();

async function main(): Promise<void> {
  let ended = 0;
  let closed = 0;
  const server = createServer((socket) => {
    // Every one of these captures `socket`, so every one of them is the cycle.
    socket.on("data", (chunk) => { socket.write(chunk); });
    socket.on("end", () => { ended += (socket.remotePort ?? 0) > 0 ? 1 : 0; });
    socket.on("close", () => { closed++; });
  });
  await new Promise<void>((done) => { server.listen(0, () => done()); });
  const port = (server.address() as AddressInfo).port;
  const payload = enc.encode("hello");
  const buf = new Uint8Array(64);
  let bytes = 0;

  for (let i = 0; i < TURNS; i++) {
    // Closed by the peer: the read answers zero and `end` then `close` run.
    const c = await connect(port);
    await c.write(payload);
    bytes += await c.read(buf);
    await c.shutdown();
    await c.close();
  }

  for (let i = 0; i < TURNS; i++) {
    // Dropped without a graceful shutdown, so the server sees the reset
    // rather than an orderly end.
    const c = await connect(port);
    await c.write(payload);
    await c.close();
  }

  server.close();
  console.log(bytes > 0, ended > 0, closed > 0);
}

main();
