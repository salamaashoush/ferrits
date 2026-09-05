// A UDP socket bound, used and given back every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/datagrams.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. A datagram socket
// is held by the same two hands a stream socket is, the program's and the
// poller's, so the shape of the mistake is the one `sockets.ts` describes: a
// count wrong in one direction leaks a descriptor per turn and takes the
// process down at the open-file limit, and wrong in the other it closes a
// socket something is still receiving on.
//
// What is here that is not there is the send, which has two paths with
// different owners. A numeric destination is parsed on the loop thread and
// sent in the same turn, so the buffer is held by the operation alone; a name
// goes to the thread pool, so the socket has to survive the program dropping
// it while the lookup is still running, and the work holds it for exactly
// that. A count that is too low on the second path frees the socket underneath
// the completion.
import { bind } from "node:dgram/promises";

const TURNS = Number(process.argv[2] ?? "500");

async function main(): Promise<void> {
  const server = await bind(0);
  const port = server.port;
  const enc = new TextEncoder();
  const payload = enc.encode("datagram");
  const inbox = new Uint8Array(64);
  let bytes = 0;
  let named = 0;
  let failed = 0;

  for (let i = 0; i < TURNS; i++) {
    // The ordinary shape: a socket bound, used and closed by the program.
    const client = await bind(0);
    await client.sendTo(payload, port, "127.0.0.1");
    bytes += await server.receive(inbox);
    // The sender is read off the socket rather than built per datagram, so
    // this is the one string a receive costs and it is one the program asked
    // for.
    bytes += server.senderAddress.length > 0 ? 1 : 0;
    await client.close();

    // The same again and never closed. Nothing else holds it, so the last
    // reference going out of scope is what returns the descriptor.
    const dangling = await bind(0);
    await dangling.sendTo(payload, port, "127.0.0.1");
    bytes += await server.receive(inbox);

    // A receive started and never waited for by anything the program keeps,
    // on a socket the program then forgets: the poller's reference is the only
    // one left when the datagram arrives, and the settle is what gives both
    // the reference and the descriptor back.
    const forgotten = await bind(0);
    const spare = new Uint8Array(16);
    void forgotten.receive(spare);
    await dangling.sendTo(payload, forgotten.port, "127.0.0.1");
  }

  // The pooled path, which is the one whose owner differs. Every turn hands a
  // name to a thread and drops the socket before the answer comes back.
  for (let i = 0; i < TURNS; i++) {
    const client = await bind(0);
    named += (await client.sendTo(payload, port, "localhost")) > 0 ? 1 : 0;
    bytes += await server.receive(inbox);
    await client.close();
  }

  // A rejection every turn, which allocates an Error and a message and hands
  // both to the promise until the `catch` takes them.
  for (let i = 0; i < TURNS; i++) {
    const client = await bind(0);
    try {
      await client.sendTo(payload, 9, "no.such.host.invalid");
    } catch (e) {
      failed += (e as Error).message.length > 0 ? 1 : 0;
    }
    await client.close();
  }

  await server.close();
  console.log(bytes > 0, named === TURNS, failed === TURNS);
}

main();
