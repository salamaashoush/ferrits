// `node:net`, written the way node's own documentation writes it: a server
// from `createServer`, a client from `connect`, and everything reported by an
// event rather than answered.
//
// This is a conformance case rather than an extension because nothing in it is
// ours. `net/promises` is the surface no engine has; this file uses none of
// it, so bun and node run the same bytes and all three have to agree.
//
// What it pins is the order, which is the whole of what an event surface
// observably is, and each socket's is kept on its own: the server's
// `connection` and the client's `connect` become ready on the same handshake,
// node orders neither against the other, and under load a loop can see them
// either way round. Two shapes are easy to get subtly wrong:
// `address()` answers a record whose `family` is the string `IPv4` where
// `dns.lookup` answers the number 4, and `listen`'s callback and a
// `listening` listener are the same slot and run in the order they were
// registered.
//
// Ports are the kernel's, so nothing here prints one.
//
// Two things are written the long way round because `@types/node` is looser
// than this runtime is. A `data` chunk is `string | Buffer` there, because
// `setEncoding` would make it the first, and `address()` is
// `string | AddressInfo | null`, because a unix socket answers a path and a
// server that is not listening answers nothing. Neither is reachable here, so
// the types are narrower and a program that leant on that would not compile
// under `tsc`. Narrowing is what makes this file portable, and `tsc --strict`
// over it is the gate that says so.
import net from "node:net";

const enc = new TextEncoder();
const served: string[] = [];
const order: string[] = [];

const server = net.createServer((s) => {
  served.push("connection from " + s.remoteAddress + " " + s.remoteFamily);
  s.on("data", (c) => {
    served.push("server data " + c.length + " bytes");
    s.write(c);
    s.end();
  });
  s.on("close", () => { served.push("server socket close"); });
});

// Registered before the one `listen` takes, so this runs first.
server.on("listening", () => { served.push("listening event"); });

server.listen(0, "127.0.0.1", () => {
  served.push("listen callback");
  const a = server.address();
  // The key order is not checked: bun enumerates `family` before `address`
  // and node the other way round, so there is no answer that matches both.
  // `@types/node` calls this `AddressInfo | string | null`: a unix socket
  // answers a path and a server that is not listening answers nothing.
  // Neither is reachable here, so this narrowing is what makes the file
  // portable rather than something the runtime needs.
  const info = a !== null && typeof a !== "string" ? a : null;
  const port = info === null ? 0 : info.port;
  console.log("address:", info === null ? "" : info.address,
              "family:", info === null ? "" : info.family,
              "port from the kernel:", port > 0);

  const client = net.connect(port, "127.0.0.1");
  client.on("connect", () => {
    order.push("client connect");
    client.write(enc.encode("ping"));
  });
  client.on("data", (c) => { order.push("client data " + c.length + " bytes"); });
  client.on("close", () => {
    order.push("client close");
    server.close();
    console.log(served.join("\n"));
    console.log(order.join("\n"));
  });
});
