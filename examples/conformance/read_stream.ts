// `fs.createReadStream`, which is `node:stream`'s own shape over the web
// stream underneath it.
//
// The difference between the two shapes is what this pins. A web stream is
// read when a reader asks; a `Readable` is read as soon as somebody is
// listening, which is what makes `rs.on("data", ...)` work at all and what
// `pause` and `resume` turn off and on. Underneath they are the same queue
// over the same source, and `for await` steps that queue directly.
import { createReadStream, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = mkdtempSync(join(tmpdir(), "tsllvm-rstream-"));
const small = join(base, "small.txt");
writeFileSync(small, "hello stream world");

// The events, in node's order: every chunk, then `end`, then `close`.
function counted(): Promise<string> {
  return new Promise<string>((resolve) => {
    const rs = createReadStream(small);
    const seen: string[] = [];
    rs.on("data", (c) => seen.push("data:" + c.length));
    rs.on("end", () => seen.push("end"));
    rs.on("close", () => {
      seen.push("close");
      resolve(seen.join(" "));
    });
  });
}
console.log("events:", await counted());

// `for await`, which steps the same queue.
const walked = createReadStream(small);
let total = 0;
for await (const chunk of walked) total += chunk.length;
console.log("for await:", total);

// A file larger than one chunk. The boundaries are observable through a `data`
// listener, and 65536 is what node reads at a time.
const big = join(base, "big.bin");
writeFileSync(big, Buffer.alloc(200000));
function chunked(): Promise<string> {
  return new Promise<string>((resolve) => {
    const rs = createReadStream(big);
    const sizes: number[] = [];
    rs.on("data", (c) => sizes.push(c.length));
    rs.on("end", () => resolve(sizes.join(",")));
  });
}
console.log("chunks:", await chunked());

// `destroy` stops the walk where it is. `close` fires and `end` does not: the
// stream was destroyed rather than read to the end.
function stopped(): Promise<string> {
  return new Promise<string>((resolve) => {
    const rs = createReadStream(big);
    const seen: string[] = [];
    let n = 0;
    rs.on("data", (c) => {
      n += c.length;
      if (n >= 65536) rs.destroy();
    });
    rs.on("end", () => seen.push("end"));
    rs.on("close", () => {
      seen.push("close");
      resolve(n + " " + seen.join(","));
    });
  });
}
console.log("destroyed:", await stopped());

// `pause` stops asking for more without losing what is queued, and `resume`
// starts again.
function paused(): Promise<number> {
  return new Promise<number>((resolve) => {
    const rs = createReadStream(big);
    let n = 0;
    rs.on("data", (c) => {
      n += c.length;
      if (n === 65536) {
        rs.pause();
        setTimeout(() => rs.resume(), 5);
      }
    });
    rs.on("end", () => resolve(n));
  });
}
console.log("paused:", await paused());

// A file that is not there is reported through the stream rather than thrown,
// and on a later tick, so the listeners registered after the call are the ones
// that hear it.
function missing(): Promise<string> {
  return new Promise<string>((resolve) => {
    const rs = createReadStream(join(base, "no-such-file"));
    const seen: string[] = [];
    // The path is replaced, the temporary directory being different every run.
    rs.on("error", (e) => seen.push("error:" + e.message.replaceAll(base, "<dir>")));
    rs.on("close", () => {
      seen.push("close");
      resolve(seen.join(" "));
    });
  });
}
console.log("missing:", await missing());

rmSync(base, { recursive: true, force: true });
