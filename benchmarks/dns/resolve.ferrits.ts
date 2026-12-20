// `resolve4` against a nameserver this program is also running.
//
// The obvious benchmark, repeated queries to whatever `/etc/resolv.conf`
// names, measures that resolver: pointed at systemd-resolved, this engine and
// node both answered in 20 ms because both were waiting on the same
// single-threaded stub. A benchmark that cannot tell two things apart is worse
// than none, so the server here is a socket in this process answering from a
// canned record, and what is left is the query machinery.
//
// The responder is deliberately the same shape under every engine: one socket,
// one datagram in, one datagram out, no parsing beyond the header. What
// differs is the client, which is the thing being measured.
import { bind } from "node:dgram/promises";
import { resolve4, setServers } from "node:dns/promises";

const BATCH = 32;
const ROUNDS = 200;
const TOTAL = BATCH * ROUNDS + 1;

// A distinct name per query, and every one the same length so that the reply
// is a fixed size and the responder never has to allocate.
//
// Distinct because bun answers a repeated name from an in-process cache: asked
// the same name 6400 times it sent one datagram and served the rest from
// memory, which is a fine thing for a runtime to do and is not a measurement
// of a resolver. The served count is in the checksum below so that an engine
// that stops querying is reported rather than congratulated.
function nameFor(i: number): string {
  return "b" + (10000 + i) + ".example.";
}

const server = await bind(0, "127.0.0.1");
setServers(["127.0.0.1:" + server.port]);

// A canned answer: the question echoed back with the response bit set, and one
// A record pointing at the name with a compression pointer to offset 12.
const inbox = new Uint8Array(512);
const reply = new Uint8Array(512);
let served = 0;

async function respond(): Promise<void> {
  for (let i = 0; i < TOTAL; i++) {
    const n = await server.receive(inbox);
    served++;
    for (let b = 0; b < n; b++) { reply[b] = inbox[b]!; }
    reply[2] = 0x81;            // response, recursion desired
    reply[3] = 0x80;            // recursion available, rcode 0
    reply[6] = 0; reply[7] = 1; // one answer
    reply[10] = 0; reply[11] = 0;   // and no additional: the OPT record goes
    // The answer has to sit immediately after the question, not after the
    // request's EDNS0 record at the end of it: a resolver reads the sections
    // in order and the counts say where each one stops.
    let o = 12;
    while (o < n && inbox[o]! !== 0) { o += inbox[o]! + 1; }
    o += 1 + 4;                     // the terminator, then type and class
    reply[o++] = 0xC0; reply[o++] = 0x0C;   // the question's name
    reply[o++] = 0; reply[o++] = 1;         // A
    reply[o++] = 0; reply[o++] = 1;         // IN
    reply[o++] = 0; reply[o++] = 0; reply[o++] = 1; reply[o++] = 0;  // ttl 256
    reply[o++] = 0; reply[o++] = 4;         // rdlength
    reply[o++] = 93; reply[o++] = 184; reply[o++] = 216; reply[o++] = 34;
    await server.sendTo(reply.slice(0, o), server.senderPort, server.senderAddress);
  }
}

const running = respond();
await resolve4(nameFor(0));

const start = Date.now();
let n = 0;
for (let round = 0; round < ROUNDS; round++) {
  const batch: Promise<string[]>[] = [];
  for (let i = 0; i < BATCH; i++) { batch.push(resolve4(nameFor(round * BATCH + i + 1))); }
  const all = await Promise.all(batch);
  for (const one of all) { n += one.length; }
}
console.log("resolve:" + (Date.now() - start));
console.log("check:" + n + ":" + served);
await running;
await server.close();
