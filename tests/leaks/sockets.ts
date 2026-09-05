// A socket opened, used and given back every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/sockets.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. A watched
// descriptor is held by two things at once, which is what makes it worth its
// own case: the program holds it for as long as its variable is in scope, and
// the poller holds it for as long as the descriptor is registered. A count
// that is wrong in one direction leaks a descriptor per turn and takes the
// process down at the open-file limit rather than growing it; wrong in the
// other it closes a socket someone is still reading.
//
// Four shapes, and each one is a different pair of hands:
//
//   a connection opened, read from and closed, which is the ordinary one.
//   a connection dropped without `close`, so the drop is what gives the
//     descriptor back rather than the program.
//   a read left outstanding on a socket the program has forgotten, so the
//     poller's reference is the only one left when the bytes arrive.
//   a connect that is refused, where the Error and its message are counted and
//     the promise owns them until the `catch` takes them.
import { listen, connect } from "node:net/promises";

const TURNS = Number(process.argv[2] ?? "500");

async function main(): Promise<void> {
  const server = await listen(0);
  const port = server.port;
  const payload = new Uint8Array(8);
  payload.fill(65);
  const buf = new Uint8Array(32);
  let bytes = 0;
  let refused = 0;

  for (let i = 0; i < TURNS; i++) {
    // The ordinary shape: both ends closed by the program.
    const client = await connect(port);
    const served = await server.accept();
    await client.write(payload);
    bytes += await served.read(buf);
    await client.close();
    await served.close();

    // The same again, and neither end is closed. Nothing else holds them, so
    // the last reference going out of scope is what returns both descriptors.
    // A count that is too high here runs the process out of them.
    const dangling = await connect(port);
    const forgotten = await server.accept();
    bytes += (await dangling.write(payload)) > 0 ? 1 : 0;
    // The read is started and never awaited to completion by anything the
    // program keeps: the poller's reference is what holds the socket up while
    // the bytes are on their way.
    void forgotten.read(buf);
  }

  // A rejection every turn, which allocates an Error and a message and hands
  // both to the promise. Port 1 is reserved and nothing listens there.
  for (let i = 0; i < TURNS; i++) {
    try {
      await connect(1);
    } catch (e) {
      refused += (e as Error).message.length > 0 ? 1 : 0;
    }
  }

  await server.close();
  console.log(bytes > 0, refused === TURNS);
}

main();
