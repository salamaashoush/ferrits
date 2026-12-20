// `node:stream/promises`, whose `pipeline` answers the outcome rather than the
// destination: the callback form hands back the sink so that a program may go
// on listening to it, and this one hands back a promise that resolves where
// the source ran out and the sink took everything.
//
// A different member and not a wrapper for exactly that reason.
import { finished, pipeline } from "node:stream/promises";
import fs from "node:fs";

const src = "/tmp/ferrits-stream-promises-in.txt";
const dst = "/tmp/ferrits-stream-promises-out.txt";
fs.writeFileSync(src, "one\ntwo\nthree\n");

await pipeline(fs.createReadStream(src), fs.createWriteStream(dst));
console.log(fs.readFileSync(dst, "utf8").trimEnd().split("\n").join(","));

// A source that fails takes the destination down with it and rejects, which is
// the whole of what `pipeline` adds over `pipe`.
let said = "resolved";
try {
  await pipeline(fs.createReadStream("/nonexistent/ferrits"), fs.createWriteStream(dst));
} catch (e) {
  said = e instanceof Error ? "rejected" : "rejected with something else";
}
console.log(said);

// `finished`, which is the other member and takes either half. What it answers
// is node's terminal state by terminal state: a stream that ran out or was
// ended resolves, and one destroyed before either rejects with the message
// both engines write.
const drained = fs.createReadStream(src);
drained.resume();
await finished(drained);
console.log("read finished");

const ended = fs.createWriteStream(dst);
ended.write(Buffer.from("x"));
ended.end();
await finished(ended);
console.log("write finished");

const missing = fs.createReadStream("/nonexistent/ferrits");
try {
  await finished(missing);
  console.log("open resolved");
} catch (e) {
  console.log("open", e instanceof Error ? e.message : String(e));
}

const gone = fs.createReadStream(src);
gone.destroy();
try {
  await finished(gone);
  console.log("destroyed resolved");
} catch (e) {
  console.log("destroyed", e instanceof Error ? e.message : String(e));
}

fs.unlinkSync(src);
fs.unlinkSync(dst);

export {};
