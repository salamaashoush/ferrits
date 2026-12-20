// `stream.pipeline`, and what it adds over `pipe`.
//
// `pipe` forwards no error, which node's own documentation warns about: a
// source that fails leaves the destination open with nothing coming and
// nobody told. `pipeline` is the same pipe with the outcome reported, so the
// callback is handed the source's own error, both ends are taken down, and
// the answer is the destination.
//
// The other half is when the callback runs. A pipe settles when the sink's
// close has *finished* rather than when it was asked for, so the file is
// whole by the time anything reads it.
import { pipeline } from "node:stream";
import {
  createReadStream,
  createWriteStream,
  mkdtempSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = mkdtempSync(join(tmpdir(), "ferrits-pipeline-"));
const src = join(base, "src.bin");
writeFileSync(src, Buffer.alloc(200000, 5));
const out = join(base, "out.bin");

// The whole file, and the size read the moment the callback runs.
await new Promise<void>((done) => {
  const answer = pipeline(createReadStream(src), createWriteStream(out), (err) => {
    console.log("copied:", String(err), statSync(out).size);
    done();
  });
  console.log("answers the destination:", answer !== null);
});

// The events both ends see, in node's order: the source says what went wrong,
// then the destination is taken down with it, and the callback runs last.
const seen: string[] = [];
await new Promise<void>((done) => {
  const from = createReadStream(join(base, "no-such-file"));
  const to = createWriteStream(join(base, "never.bin"));
  // The path is replaced, the temporary directory being different every run.
  from.on("error", (e) => seen.push("src error:" + e.message.replaceAll(base, "<dir>")));
  to.on("error", (e) => seen.push("dst error:" + e.message.replaceAll(base, "<dir>")));
  to.on("close", () => seen.push("dst close"));
  pipeline(from, to, (err) => {
    seen.push("cb:" + (err ? err.message.replaceAll(base, "<dir>") : "none"));
    done();
  });
});
console.log("failed:", seen.join(" | "));

// A destination that cannot be opened says which path, the same way the source
// does: the error a pipe reports is the stream's own and not a sentence about
// it.
await new Promise<void>((done) => {
  pipeline(createReadStream(src), createWriteStream(join(base, "no-such-dir", "x.bin")), (err) => {
    console.log("unwritable:", err ? err.message.replaceAll(base, "<dir>") : "none");
    done();
  });
});

// `pipe` on the same failure forwards nothing, which is the difference the
// two exist for.
const quiet: string[] = [];
await new Promise<void>((done) => {
  const from = createReadStream(join(base, "no-such-file"));
  const to = createWriteStream(join(base, "quiet.bin"));
  from.on("error", () => quiet.push("src error"));
  to.on("error", () => quiet.push("dst error"));
  to.on("close", () => quiet.push("dst close"));
  from.pipe(to);
  setTimeout(() => done(), 40);
});
console.log("pipe forwards:", quiet.join(" | "));

rmSync(base, { recursive: true, force: true });
