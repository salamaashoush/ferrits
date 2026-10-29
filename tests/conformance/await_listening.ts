// A tick that settles what a top-level `await` waits on ends the wait, even
// with a listening socket keeping the loop up: `listening` is emitted on the
// tick after `listen`, and the loop used to sleep on the socket instead.
import net from "node:net";

const server = net.createServer((socket) => {
  socket.end("bye");
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", () => done()));
console.log("listening", server.listening);

const port = (server.address() as net.AddressInfo).port;
const got = await new Promise<string>((done) => {
  let text = "";
  const c = net.connect(port, "127.0.0.1");
  c.on("data", (d: Buffer) => (text += d.toString()));
  c.on("close", () => done(text));
});
console.log("read", got);
await new Promise<void>((done) => server.close(() => done()));
console.log("closed", server.listening);
