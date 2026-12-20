// `fs.createReadStream` and `createWriteStream`, which are `node:stream`'s own
// shapes over the web streams underneath them.
//
// The difference between the two shapes is what this pins. A web stream is
// read when a reader asks; a `Readable` is read as soon as somebody is
// listening, which is what makes `rs.on("data", ...)` work at all and what
// `pause` and `resume` turn off and on. Underneath they are the same queue
// over the same source, and `for await` steps that queue directly.
import {
  createReadStream,
  createWriteStream,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = mkdtempSync(join(tmpdir(), "ferrits-rstream-"));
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

// ------------------------------------------------------------ the write half
//
// The same shape from the other end. `write` answers whether the caller may
// keep going rather than whether the bytes have gone, `drain` says when it may
// go on, and `finish` fires once what was asked for has gone.
const out = join(base, "out.txt");
function events(): Promise<string> {
  return new Promise<string>((resolve) => {
    const ws = createWriteStream(out);
    const order: string[] = [];
    ws.on("finish", () => order.push("finish"));
    ws.on("close", () => {
      order.push("close");
      resolve(order.join(" ") + " " + readFileSync(out, "utf8"));
    });
    ws.write(Buffer.from("one "));
    ws.write(Buffer.from("two"));
    ws.end();
  });
}
console.log("wrote:", await events());

// The mark is 16384 because node's is, and it is what decides the answer: each
// of these is four times that, so every one of them says stop.
const many = join(base, "many.bin");
function told(): Promise<number> {
  return new Promise<number>((resolve) => {
    const ws = createWriteStream(many);
    let stops = 0;
    for (let i = 0; i < 8; i++) if (!ws.write(Buffer.alloc(65536))) stops++;
    ws.on("finish", () => resolve(stops));
    ws.end();
  });
}
console.log("told to stop:", await told());

// `pipe`, which is the two halves against each other: the reads are paced by
// what the writes have taken, and the destination is ended when the source
// runs out.
const copy = join(base, "copy.bin");
function piped(): Promise<number> {
  return new Promise<number>((resolve) => {
    const rs = createReadStream(big);
    const ws = createWriteStream(copy);
    ws.on("finish", () => resolve(statSync(copy).size));
    rs.pipe(ws);
  });
}
console.log("piped:", await piped());

// A path whose directory is not there is reported through the stream, on a
// later tick, exactly as the read half reports a missing file.
function unwritable(): Promise<string> {
  return new Promise<string>((resolve) => {
    const ws = createWriteStream(join(base, "no-such-dir", "x.txt"));
    const seen: string[] = [];
    ws.on("error", (e) => seen.push("error:" + e.message.replaceAll(base, "<dir>")));
    ws.on("close", () => {
      seen.push("close");
      resolve(seen.join(" "));
    });
  });
}
console.log("unwritable:", await unwritable());

rmSync(base, { recursive: true, force: true });
