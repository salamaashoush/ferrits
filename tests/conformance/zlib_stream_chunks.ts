// A zlib stream's chunks, which are node's to the byte.
//
// node inflates into a buffer of `chunkSize` bytes, hands on what each call
// into the library wrote, and starts a fresh buffer where one filled. So a
// chunk ends where the buffer does or where a write's input ran out, and the
// lengths a program sees are decided by those two and nothing else. They are
// what is printed here, over input compressed once and written down, because
// two compressors need not agree on the bytes and an inflater has no choice.
import { Readable } from "node:stream";
import { createGunzip, createInflate, createUnzip, createGzip, gunzipSync } from "node:zlib";

const GZIP =
  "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" +
  "4C4AAA==";
const DEFLATE =
  "eNpNkWtuhDAMhK/iI+Qd+zgBwoI2QAVZrXr7SokN/QVyJt94Jt91n46vC1Dy/qpLIPlBGHJNHq7fbTiKjjB85jmfmmDJacqn" +
  "M02gkQ+iILyCcfns7xBhKMf49qoJMUIqP0uyBFMuNZGFKc8l1Wx1v+AJrnrmtKGQCKb1qmkfMzqeGQffvrKDV9q25KjfdqF/" +
  "TR9bgnXv+NgnpKGeaS351HhzY2Sc92xg1X2oLSMtZ453WA6DEtogc4wW36iFaLhE3zvVphdjehFID7TZYWgy6iq0Qn62xqcx" +
  "NguSg9S9c6P/i4PmSealC3LNTMkOSl7FyDM6kT4kMjJDqU0H7p27+gPgzcou";

const packed = Buffer.from(GZIP, "base64");
const whole = gunzipSync(packed);

function same(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

// Piped in three writes of different lengths and read with `for await`.
async function piped(): Promise<void> {
  const parts = [packed.subarray(0, 100), packed.subarray(100, 1500), packed.subarray(1500)];
  const gunzip = createGunzip({ chunkSize: 1024 });
  const lengths: number[] = [];
  const got: Buffer[] = [];
  const out = Readable.from(parts).pipe(gunzip);
  console.log("pipe answers its destination:", out === gunzip);
  for await (const chunk of out) {
    lengths.push(chunk.length);
    got.push(chunk);
  }
  console.log("piped:", lengths.join(","));
  console.log("piped whole:", same(Buffer.concat(got), whole), gunzip.bytesWritten === packed.length);
}

// The same stream heard rather than stepped, and written by hand.
function heard(): Promise<void> {
  return new Promise((resolve) => {
    const gunzip = createGunzip({ chunkSize: 4096 });
    const log: string[] = [];
    let total = 0;
    gunzip.on("data", (chunk: Buffer) => {
      total += chunk.length;
      log.push("data " + chunk.length);
    });
    gunzip.on("finish", () => log.push("finish"));
    gunzip.on("end", () => log.push("end"));
    gunzip.on("close", () => {
      log.push("close");
      console.log("heard:", log.join(" | "));
      console.log("heard whole:", total === whole.length);
      resolve();
    });
    log.push("write " + gunzip.write(packed.subarray(0, 2000)));
    gunzip.end(packed.subarray(2000));
  });
}

// The default buffer, which is sixteen kilobytes.
async function byDefault(): Promise<void> {
  const gunzip = createGunzip();
  const lengths: number[] = [];
  gunzip.end(packed);
  for await (const chunk of gunzip) lengths.push(chunk.length);
  console.log("default:", lengths.join(","));
}

// A reader that is not reading holds the inflate where its buffer filled:
// what has gone into the library stops short of what was written.
async function heldBack(): Promise<void> {
  const gunzip = createGunzip({ chunkSize: 512, readableHighWaterMark: 1024 } as object);
  gunzip.end(packed);
  await new Promise<void>((resolve) => setTimeout(resolve, 30));
  console.log("held back:", gunzip.bytesWritten > 0, gunzip.bytesWritten < packed.length);
  let total = 0;
  let longest = 0;
  for await (const chunk of gunzip) {
    total += chunk.length;
    if (chunk.length > longest) longest = chunk.length;
  }
  console.log("then read:", total === whole.length, longest, gunzip.bytesWritten === packed.length);
}

// `unzip` reads whichever framing the first bytes say, and a gzip stream may
// be two members end to end.
async function framings(): Promise<void> {
  const viaGzip = createUnzip();
  viaGzip.end(packed);
  let a = 0;
  for await (const chunk of viaGzip) a += chunk.length;
  const viaZlib = createUnzip();
  viaZlib.end(Buffer.from(DEFLATE, "base64"));
  let b = 0;
  for await (const chunk of viaZlib) b += chunk.length;
  console.log("unzip:", a === whole.length, b);

  const twice = createGunzip();
  twice.write(packed);
  twice.end(packed);
  let c = 0;
  for await (const chunk of twice) c += chunk.length;
  console.log("two members:", c === 2 * whole.length);

  // What follows a zlib stream is not read, and the stream ends where it did.
  const padded = createInflate();
  padded.end(Buffer.concat([Buffer.from(DEFLATE, "base64"), Buffer.from("trailing bytes")]));
  let d = 0;
  for await (const chunk of padded) d += chunk.length;
  console.log("trailing bytes:", d === b);
}

// One stream into another, which is `pipe` answering what it was handed.
async function chained(): Promise<void> {
  const back = Readable.from([whole.subarray(0, 5000), whole.subarray(5000)])
    .pipe(createGzip({ level: 1 }))
    .pipe(createGunzip({ chunkSize: 4096 }));
  const got: Buffer[] = [];
  for await (const chunk of back) got.push(chunk);
  console.log("chained:", same(Buffer.concat(got), whole));
}

async function main(): Promise<void> {
  await piped();
  await heard();
  await byDefault();
  await heldBack();
  await framings();
  await chained();
}
main();
