// The same, under node, with the same responder in the same process. Node's
// client is c-ares; the server below is `node:dgram` and answers the identical
// canned record, so what differs between the two files is the resolver.
import dgram from "node:dgram";
import { Resolver } from "node:dns/promises";

const BATCH = 32;
const ROUNDS = 200;

// A distinct name per query, every one the same length. See the note in
// `resolve.ferrits.ts`: a repeated name lets an engine answer from its own
// cache, which measures the cache rather than the resolver.
function nameFor(i: number): string {
  return "b" + (10000 + i) + ".example.";
}

const server = dgram.createSocket("udp4");
let served = 0;
server.on("message", (msg, rinfo) => {
  served++;
  const reply = Buffer.alloc(msg.length + 16);
  msg.copy(reply);
  reply[2] = 0x81;
  reply[3] = 0x80;
  reply[6] = 0; reply[7] = 1;
  reply[10] = 0; reply[11] = 0;
  // The answer has to sit immediately after the question, not after the
  // request's EDNS0 record at the end of it: a resolver reads the sections in
  // order and the counts say where each one stops.
  let o = 12;
  while (o < msg.length && msg[o] !== 0) { o += msg[o]! + 1; }
  o += 1 + 4;
  reply[o++] = 0xC0; reply[o++] = 0x0C;
  reply[o++] = 0; reply[o++] = 1;
  reply[o++] = 0; reply[o++] = 1;
  reply[o++] = 0; reply[o++] = 0; reply[o++] = 1; reply[o++] = 0;
  reply[o++] = 0; reply[o++] = 4;
  reply[o++] = 93; reply[o++] = 184; reply[o++] = 216; reply[o++] = 34;
  server.send(reply.subarray(0, o), rinfo.port, rinfo.address);
});

await new Promise<void>((resolve) => server.bind(0, "127.0.0.1", () => resolve()));
const resolver = new Resolver();
resolver.setServers(["127.0.0.1:" + server.address().port]);

await resolver.resolve4(nameFor(0));

const start = Date.now();
let n = 0;
for (let round = 0; round < ROUNDS; round++) {
  const batch: Promise<string[]>[] = [];
  for (let i = 0; i < BATCH; i++) { batch.push(resolver.resolve4(nameFor(round * BATCH + i + 1))); }
  const all = await Promise.all(batch);
  for (const one of all) { n += one.length; }
}
console.log("resolve:" + (Date.now() - start));
console.log("check:" + n + ":" + served);
server.close();
