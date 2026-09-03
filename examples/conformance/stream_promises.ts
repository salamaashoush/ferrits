// `node:stream/promises`, whose `pipeline` answers the outcome rather than the
// destination: the callback form hands back the sink so that a program may go
// on listening to it, and this one hands back a promise that resolves where
// the source ran out and the sink took everything.
//
// A different member and not a wrapper for exactly that reason.
import { pipeline } from "node:stream/promises";
import fs from "node:fs";

const src = "/tmp/tsllvm-stream-promises-in.txt";
const dst = "/tmp/tsllvm-stream-promises-out.txt";
fs.writeFileSync(src, "one\ntwo\nthree\n");

await pipeline(fs.createReadStream(src), fs.createWriteStream(dst));
console.log(fs.readFileSync(dst, "utf8").trimEnd().split("\n").join(","));

// A source that fails takes the destination down with it and rejects, which is
// the whole of what `pipeline` adds over `pipe`.
let said = "resolved";
try {
  await pipeline(fs.createReadStream("/nonexistent/tsllvm"), fs.createWriteStream(dst));
} catch (e) {
  said = e instanceof Error ? "rejected" : "rejected with something else";
}
console.log(said);

fs.unlinkSync(src);
fs.unlinkSync(dst);

export {};
