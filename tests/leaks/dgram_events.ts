// A datagram socket driven by listeners that capture it, and the record each
// message hands over beside the bytes.
//
//   ./target/release/tsllvm build --stats examples/leaks/dgram_events.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. Two things are
// measured here and only the first is what `net_events.ts` already covers.
//
// The cycle: every listener below captures the socket it is registered on, so
// the socket holds the listener, the listener holds the closure, and the
// closure captured the socket. The listeners go when the socket reaches its
// terminal state rather than when its count runs out, which is what breaks it.
//
// The record: a `message` listener is handed an `rinfo` the runtime built, and
// the runtime can never name the shape it built. The counting pair for it
// travels as an argument at registration, and this is what says it arrives and
// is used: without it every datagram would leak two strings and a block.
import dgram from "node:dgram";
const TURNS = Number(process.argv[2] ?? "200");
const enc = new TextEncoder();
async function main(): Promise<void> {
  let seen = 0;
  for (let i = 0; i < TURNS; i++) {
    await new Promise<void>((done) => {
      const s = dgram.createSocket("udp4");
      // Both listeners capture the socket, which is the cycle.
      s.on("message", (msg, rinfo) => {
        seen += msg.length + rinfo.size + rinfo.address.length;
        s.close();
      });
      s.on("close", () => { done(); });
      s.on("listening", () => {
        const a = s.address();
        const c = dgram.createSocket("udp4");
        c.send(enc.encode("x"), a.port, "127.0.0.1");
        c.close();
      });
      s.bind(0, "127.0.0.1");
    });
  }
  console.log(seen > 0);
}
main();
