// A datagram round trip, N times, in one process: a client sends, an echo
// socket sends it back, and the client waits for it.
//
// What this measures is the cost of one packet each way through the API,
// which is where the two shapes differ. Node hands a listener a fresh
// `Buffer` and a fresh `rinfo` object for every datagram, so a round trip
// costs four allocations before the program has looked at any of them. Here
// the bytes go into a buffer the program already has and the sender is left on
// the socket, so a round trip allocates nothing at all.
//
// The buffer is exactly the payload length, so the echo sends back what it
// received with no copy and no slice: what is being compared is the transfer,
// not `Uint8Array` arithmetic.
import { bind } from "node:dgram/promises";

const N = 100000;
const SIZE = 64;

const echo = await bind(0);
const client = await bind(0);
const echoPort = echo.port;

const payload = new Uint8Array(SIZE);
payload.fill(65);
const echoBuf = new Uint8Array(SIZE);
const clientBuf = new Uint8Array(SIZE);

async function echoLoop(): Promise<void> {
  for (let i = 0; i < N; i++) {
    await echo.receive(echoBuf);
    await echo.sendTo(echoBuf, echo.senderPort, echo.senderAddress);
  }
}

const start = Date.now();
const running = echoLoop();
let sum = 0;
for (let i = 0; i < N; i++) {
  await client.sendTo(payload, echoPort, "127.0.0.1");
  sum += await client.receive(clientBuf);
}
await running;
console.log("pingpong:" + (Date.now() - start));
console.log("check:" + sum);
await echo.close();
await client.close();
