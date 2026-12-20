// A zlib stream every turn, each of the ways one ends.
//
//   ./target/release/ferrits --stats tests/leaks/zlib_stream.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes.
//
// A stream is two halves, a sink between them that outlives a write still on
// the pool, and listeners that capture the stream they are on. Each of those
// is a reference somebody has to give back, and which path gives it back is
// different for a stream read to its end, one that failed, one destroyed, one
// left part way through a loop and one walked as an `AsyncIterable`.
import { Readable } from "node:stream";
import { createGunzip, createGzip, gzipSync } from "node:zlib";

const N = Number(process.argv[2] ?? "200");

const text = Buffer.from("the quick brown fox jumps over the lazy dog ".repeat(200));
const packed = gzipSync(text);

function closed(stream: ReturnType<typeof createGzip>): Promise<void> {
  return new Promise((resolve) => stream.on("close", () => resolve()));
}

async function heard(): Promise<number> {
  const gzip = createGzip();
  let bytes = 0;
  gzip.on("data", (chunk: Buffer) => {
    bytes += chunk.length > 0 ? 1 : 0;
  });
  gzip.on("finish", () => {
    bytes = gzip.bytesWritten;
  });
  gzip.write(text);
  gzip.end(text);
  await closed(gzip);
  return bytes;
}

async function walked(stop: number): Promise<number> {
  let bytes = 0;
  for await (const chunk of Readable.from([packed]).pipe(createGunzip({ chunkSize: 1024 }))) {
    bytes += chunk.length;
    if (bytes >= stop) break;
  }
  return bytes;
}

async function total(source: AsyncIterable<Uint8Array>): Promise<number> {
  let bytes = 0;
  for await (const chunk of source) bytes += chunk.length;
  return bytes;
}

async function failed(): Promise<number> {
  const gunzip = createGunzip();
  gunzip.end(packed.subarray(0, 40));
  try {
    return await total(gunzip);
  } catch (error) {
    return (error as Error).message.length;
  }
}

async function destroyed(): Promise<number> {
  const gunzip = createGunzip();
  let heardError = 0;
  gunzip.on("error", (error: Error) => {
    heardError = error.message.length + (gunzip.destroyed ? 1 : 0);
  });
  gunzip.write(packed.subarray(0, 100));
  gunzip.destroy(new Error("given up"));
  await closed(gunzip);
  const quiet = createGzip();
  quiet.write(text);
  quiet.destroy();
  return heardError;
}

let seen = 0;
for (let i = 0; i < N; i++) {
  seen += await heard();
  seen += await walked(1 << 30);
  seen += await walked(2000);
  seen += await total(Readable.from([packed.subarray(0, 500), packed.subarray(500)]).pipe(createGunzip()));
  seen += await failed();
  seen += await destroyed();
}
console.log("seen " + seen);
