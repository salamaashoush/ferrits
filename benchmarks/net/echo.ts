// An echo over a TCP socket, driven by `node:net`'s own events.
//
// One file for all three engines, which is what the event surface being node's
// rather than ours buys: there is no adapter in the way and no argument about
// whose fastest path is being measured.
//
// The client and the server are the same process, so what this measures is a
// round trip through the loop: a write, a readable event on the far side, a
// write back, and a readable event here. TCP coalesces, so the finish line is
// bytes rather than events; counting `data` events would count how the kernel
// happened to split the stream.
import net from "node:net";

const SIZE = 512;
const TOTAL = 40 * 1024 * 1024;
const payload = new Uint8Array(SIZE);
payload.fill(88);

const server = net.createServer((s) => {
  s.on("data", (c) => { s.write(c); });
});

server.listen(0, "127.0.0.1", () => {
  const a = server.address() as net.AddressInfo;
  const client = net.connect(a.port, "127.0.0.1");
  let echoed = 0;
  let start = 0;

  client.on("connect", () => {
    start = Date.now();
    client.write(payload);
  });
  client.on("data", (c) => {
    echoed += c.length;
    if (echoed >= TOTAL) {
      console.log("echo:" + (Date.now() - start));
      console.log("check:" + echoed);
      client.destroy();
      server.close();
      return;
    }
    client.write(payload);
  });
});
