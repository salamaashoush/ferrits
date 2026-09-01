// The load generator, which is this compiler's own HTTP/2 client and is the
// same one against every server. That is what makes the number about the
// server: whatever the client costs, it costs the same three times.
//
// `depth` is how many requests are in flight at once. One is a round trip per
// request and measures latency; anything above it measures how well the server
// multiplexes, which is the whole of what HTTP/2 is for.
import { connect } from "node:http2";
import { CERT } from "./cert.ts";

const port = Number(process.argv[2]!);
const total = Number(process.argv[3]!);
const depth = Number(process.argv[4]!);

const s = await connect("127.0.0.1", port, { ca: CERT });
// A warm-up, so what is timed is neither the handshake nor the first HPACK
// table.
for (let i = 0; i < 500; i++) await s.request("GET", "/warm");

let bytes = 0;
const t0 = Date.now();
let done = 0;
while (done < total) {
  const batch = Math.min(depth, total - done);
  const pending: Promise<Response>[] = [];
  for (let i = 0; i < batch; i++) pending.push(s.request("GET", "/x"));
  for (let i = 0; i < batch; i++) {
    const r = await pending[i]!;
    if (r.status !== 200) throw new Error("status " + r.status);
    bytes += (await r.text()).length;
  }
  done += batch;
}
const dt = Date.now() - t0;
// The rate, and then the checksum every engine has to agree on: the same
// answer, the same number of times.
console.log("rate:" + Math.round(total / (dt / 1000)));
console.log("check:" + bytes);
await s.close();
