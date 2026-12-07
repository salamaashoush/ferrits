// engines-only: Node's callback-based `dgram.Socket` oracle for `dgram_parity.ts`.
import * as dgram from "node:dgram";

const server = dgram.createSocket("udp4");
const client = dgram.createSocket("udp4");

let got = "";
let gotRemotePort = 0;

server.on("message", (msg, rinfo) => {
  got = new TextDecoder().decode(msg);
  gotRemotePort = rinfo.port;
});

await new Promise<void>((resolve) => server.bind(0, "127.0.0.1", () => resolve()));
const saddr = server.address();

await new Promise<void>((resolve) => client.bind(0, "127.0.0.1", () => resolve()));

client.setRecvBufferSize(65536);
client.setSendBufferSize(65536);
console.log("bufs:", client.getRecvBufferSize() >= 65536, client.getSendBufferSize() >= 65536);
console.log("queue:", client.getSendQueueSize(), client.getSendQueueCount());

console.log("ref:", client.unref() === client, client.ref() === client);

await new Promise<void>((resolve) => client.connect(saddr.port, "127.0.0.1", () => resolve()));
const raddr = client.remoteAddress();
console.log("remote:", raddr.address, raddr.family, raddr.port === saddr.port);

client.send(new TextEncoder().encode("ping-connected"));
await new Promise((r) => setTimeout(r, 30));
console.log("recv:", got, gotRemotePort > 0);

client.disconnect();
let threw = false;
try {
  client.remoteAddress();
} catch {
  threw = true;
}
console.log("disconnected:", threw);

await new Promise<void>((resolve) => client.close(() => resolve()));
await new Promise<void>((resolve) => server.close(() => resolve()));
