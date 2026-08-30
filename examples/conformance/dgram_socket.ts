// `node:dgram`, written the way node's own documentation writes it: a socket
// from `createSocket`, `bind`, and a datagram delivered to a `message`
// listener rather than answered.
//
// A conformance case rather than an extension because nothing here is ours.
// `dgram/promises` is the surface no engine has; this file uses none of it.
//
// The `message` event is the one here handed two arguments, which is why the
// runtime's emit takes a count rather than a flag: `rinfo` is a record built
// per datagram, exactly as node builds one, and `size` is the datagram's
// length reported beside the bytes.
//
// Ports are the kernel's, so nothing here prints one.
import dgram from "node:dgram";

const dec = new TextDecoder();
const enc = new TextEncoder();
const order: string[] = [];

const server = dgram.createSocket("udp4");

server.on("message", (msg, rinfo) => {
  order.push("server got " + dec.decode(msg) + " family " + rinfo.family
             + " size " + rinfo.size);
  server.send(enc.encode("pong"), rinfo.port, rinfo.address);
});

server.on("listening", () => {
  const a = server.address();
  order.push("listening family " + a.family + " port " + (a.port > 0));

  const client = dgram.createSocket("udp4");
  // `once`, so a second datagram would not reach it.
  client.once("message", (msg, rinfo) => {
    order.push("client got " + dec.decode(msg) + " from " + rinfo.address
               + " size " + rinfo.size);
    client.close();
    server.close();
    console.log(order.join("\n"));
  });
  client.send(enc.encode("ping"), a.port, "127.0.0.1");
});

server.bind(0, "127.0.0.1");
