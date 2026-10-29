// `node:net`'s event surface: a server, a connection listener, and a socket
// read by `data` rather than by asking.
//
// The client half is `net/promises`, which no engine has, so this file cannot
// run under one. `net_events.reference.ts` beside it is the same program with
// both halves written against node's own `net`, and `just conformance` requires the two
// to print the same thing.
//
// What is being pinned is the order, which is the whole of what an event
// surface observably is: `listening` before any connection, `data` for every
// chunk, then `end` when the peer half-closes, then `close` once. Node emits
// `close` after `end` and emits it exactly once however the socket got there,
// and a listener registered for an event that never fires is never called.
import { createServer } from "node:net";
import type { AddressInfo } from "node:net";
import { connect } from "node:net/promises";

const enc = new TextEncoder();
const dec = new TextDecoder();

async function main(): Promise<void> {
  const order: string[] = [];

  const server = createServer((socket) => {
    order.push("connection");
    // Every listener here captures `socket`, which is the cycle
    // `tests/leaks/net_events.ts` measures and this file ignores.
    socket.on("data", (chunk) => {
      order.push("data " + dec.decode(chunk as Buffer));
      socket.write(chunk);
    });
    socket.on("end", () => { order.push("end"); });
    socket.on("close", () => { order.push("close"); });
  });

  server.on("listening", () => { order.push("listening"); });
  await new Promise<void>((done) => { server.listen(0, () => done()); });
  const port = (server.address() as AddressInfo).port;
  console.log("port is the one the kernel gave:", port > 0);

  const client = await connect(port);
  await client.write(enc.encode("one"));
  const buf = new Uint8Array(64);
  const first = await client.read(buf);
  console.log("echoed:", dec.decode(buf.slice(0, first)));

  await client.write(enc.encode("two"));
  const second = await client.read(buf);
  console.log("echoed:", dec.decode(buf.slice(0, second)));

  // Half-close, so the server reads zero and reaches `end` and then `close`.
  await client.shutdown();
  // One more read, which is what waits for the server to have finished: its
  // `close` runs before this answers zero.
  const last = await client.read(buf);
  console.log("after shutdown the peer sends nothing more:", last === 0);
  await client.close();
  server.close();

  console.log("order: " + order.join(", "));
}

main();
