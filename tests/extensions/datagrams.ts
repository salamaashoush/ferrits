// A UDP exchange, which is the smallest program that needs everything
// `runtime/dgram.c` decides.
//
// `dgram/promises` is not JavaScript, so no engine can run this file.
// `datagrams.reference.ts` beside it is the same program written against
// node's own `dgram`, with the receive queue and the sender bookkeeping done by
// hand out of events, and `just conformance` runs that one under the engine and requires
// the output to be identical. So the semantics are pinned against a real
// engine; what differs is the spelling.
//
// What each part is here to prove, in order:
//
//   a socket bound to port zero reports the port the kernel gave it.
//   an exchange where the datagram has already arrived, so `recvfrom` answers
//     on the first try and the poller is never asked anything.
//   an exchange where the receive is outstanding first, so it parks and the
//     poller is what wakes it. These are different paths and only the second
//     one registers a descriptor.
//   the sender, which is read off the socket rather than built per datagram,
//     and which has to name the socket that actually sent the last one.
//   a datagram longer than the buffer, which is truncated with the excess
//     gone, because that is what the socket API leaves no way around.
//   an empty datagram, which is a thing UDP has and which is not the same
//     answer as no datagram at all.
//   a destination that is a name rather than an address, which is the one path
//     through the thread pool.
//   a name that does not resolve, whose rejection carries node's wording.
import { bind } from "node:dgram/promises";

const enc = new TextEncoder();
const dec = new TextDecoder();

async function main(): Promise<void> {
  const server = await bind(0);
  const client = await bind(0);
  const inbox = new Uint8Array(32);

  console.log("bound", server.address, server.port > 0, client.port > 0);

  // Already arrived: the send completes before the receive is asked for.
  await client.sendTo(enc.encode("first"), server.port, "127.0.0.1");
  const a = await server.receive(inbox);
  console.log("ready", a, dec.decode(inbox.slice(0, a)),
              server.senderAddress, server.senderPort === client.port);

  // Parked: the receive is outstanding before anything has been sent, so it
  // goes through the poller.
  const waiting = server.receive(inbox);
  await client.sendTo(enc.encode("second"), server.port, "127.0.0.1");
  const b = await waiting;
  console.log("parked", b, dec.decode(inbox.slice(0, b)));

  // Two senders, so that the sender the socket reports is the one that sent
  // the datagram just answered rather than whichever spoke first.
  const other = await bind(0);
  await other.sendTo(enc.encode("third"), server.port, "127.0.0.1");
  const c = await server.receive(inbox);
  console.log("sender", dec.decode(inbox.slice(0, c)),
              server.senderPort === other.port,
              server.senderPort === client.port);

  // Truncation: what fitted, and the rest is gone.
  const small = new Uint8Array(4);
  await client.sendTo(enc.encode("truncate me"), server.port, "127.0.0.1");
  const d = await server.receive(small);
  console.log("truncated", d, dec.decode(small.slice(0, d)));

  // An empty datagram is not the end of anything, which is the whole
  // difference between a datagram socket and a stream.
  await client.sendTo(new Uint8Array(0), server.port, "127.0.0.1");
  const e = await server.receive(inbox);
  console.log("empty", e);

  // A name rather than an address, which is the path through the pool.
  await client.sendTo(enc.encode("byname"), server.port, "localhost");
  const g = await server.receive(inbox);
  console.log("byname", g, dec.decode(inbox.slice(0, g)));

  // A name that does not resolve, in node's own words.
  try {
    await client.sendTo(enc.encode("x"), 9, "no.such.host.invalid");
    console.log("lookup resolved, which it should not have");
  } catch (err) {
    console.log("lookup", (err as Error).message);
  }

  // A second receive while one is outstanding has no order that makes both
  // right, so it is refused by name rather than left to interleave.
  const held = server.receive(inbox);
  try {
    await server.receive(inbox);
    console.log("a second receive was allowed, which it should not be");
  } catch (err) {
    console.log("refused", (err as Error).message.length > 0);
  }
  await client.sendTo(enc.encode("last"), server.port, "127.0.0.1");
  console.log("held", await held);

  // A closed socket answers its own two words rather than passing EBADF up.
  await server.close();
  try {
    await server.receive(inbox);
    console.log("a closed socket received, which it should not have");
  } catch (err) {
    console.log("closed", (err as Error).message);
  }
  // Closing twice is not an error, exactly as a FileHandle's is not.
  await server.close();

  await client.close();
  await other.close();
  console.log("done");
}

main();
