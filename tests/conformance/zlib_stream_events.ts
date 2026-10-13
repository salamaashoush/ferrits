// A zlib stream's events, and how one ends.
//
// node's is a `Transform`: `finish` when the write half has taken everything,
// `end` when the read half has handed everything over, `close` after both,
// and `error` and then `close` alone where the stream failed.
//
// A compressor's chunks are its own to cut, zlib's and zlib-ng's differently,
// so a run of `data` events is written once here and what is checked of the
// bytes is that they inflate to what went in. Nothing here is timed against
// the loop either: each call into the library is a trip to the threadpool,
// and whether one lands ahead of an immediate is a race in node as well.
import { Readable } from "node:stream";
import {
  type Gzip,
  createDeflate,
  createGunzip,
  createGzip,
  createInflate,
  deflateSync,
  gunzipSync,
  gzipSync,
  inflateSync,
} from "node:zlib";

function body(n: number): Buffer {
  const out = Buffer.alloc(n);
  let x = 7;
  for (let i = 0; i < n; i++) {
    x = (x * 48271) % 2147483647;
    out[i] = 97 + (x % 23);
  }
  return out;
}

function same(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

function closed(stream: Gzip): Promise<void> {
  return new Promise((resolve) => stream.on("close", () => resolve()));
}

// Three writes and the end in one turn.
async function order(): Promise<void> {
  const gzip = createGzip();
  const log: string[] = [];
  const got: Buffer[] = [];
  const note = (what: string) => {
    if (log[log.length - 1] !== what) log.push(what);
  };
  gzip.on("data", (chunk: Buffer) => {
    got.push(chunk);
    note("data");
  });
  gzip.on("finish", () => note("finish"));
  gzip.on("end", () => note("end"));
  gzip.on("close", () => note("close"));
  gzip.on("drain", () => note("drain"));
  const parts = [body(1000), body(40000), body(10)];
  for (const part of parts) log.push("write " + gzip.write(part));
  gzip.end();
  await closed(gzip);
  console.log("order:", log.join(" | "));
  console.log("round trip:", same(gunzipSync(Buffer.concat(got)), Buffer.concat(parts)));
  console.log("counted:", gzip.bytesWritten, gzip.destroyed);
}

// A write past the mark is told to stop, and `drain` says when to go on.
async function drained(): Promise<void> {
  const gzip = createGzip({ writableHighWaterMark: 1024 } as object);
  const log: string[] = [];
  gzip.on("data", () => {});
  gzip.on("drain", () => {
    log.push("drain");
    log.push("write " + gzip.write(body(10)));
    gzip.end();
  });
  gzip.on("finish", () => log.push("finish"));
  log.push("write " + gzip.write(body(500)));
  log.push("write " + gzip.write(body(2000)));
  await closed(gzip);
  console.log("drained:", log.join(" | "));
}

// `flush` hands on what the compressor was holding, and says when it has.
async function flushed(): Promise<void> {
  const deflate = createDeflate();
  const got: Buffer[] = [];
  deflate.on("data", (chunk: Buffer) => got.push(chunk));
  const text = body(3000);
  deflate.write(text);
  const held = await new Promise<number>((resolve) => {
    deflate.flush(() => resolve(Buffer.concat(got).length));
  });
  deflate.end();
  await closed(deflate);
  const all = Buffer.concat(got);
  console.log("flushed:", held > 2, held < all.length, same(inflateSync(all), text));
}

type Failure = Error & { code?: string; errno?: number };

// A write after `end` destroys the stream: `error` and `close`, and no
// `finish`, the end it was owed having been given up with it.
async function writtenAfterEnd(): Promise<void> {
  const gzip = createGzip();
  const log: string[] = [];
  gzip.on("data", () => {});
  gzip.on("error", (error: Failure) => log.push(`error ${error.code} ${error.message}`));
  gzip.on("finish", () => log.push("finish"));
  gzip.on("end", () => log.push("end"));
  gzip.on("close", () => log.push("close"));
  gzip.end(body(100));
  log.push("write " + gzip.write(body(10)));
  await closed(gzip);
  console.log("written after end:", log.join(" | "));
}

// Bytes that are no stream at all: `error` and `close`, and neither `finish`
// nor `end`.
async function broken(): Promise<void> {
  const gunzip = createGunzip();
  const log: string[] = [];
  gunzip.on("data", (chunk: Buffer) => log.push("data " + chunk.length));
  gunzip.on("error", (error: Failure) =>
    log.push(`error ${error.name}: ${error.message} ${error.code} ${error.errno}`));
  gunzip.on("finish", () => log.push("finish"));
  gunzip.on("end", () => log.push("end"));
  gunzip.on("close", () => log.push("close"));
  gunzip.write(Buffer.from("this is not gzip at all, no"));
  gunzip.end();
  await closed(gunzip);
  console.log("broken:", log.join(" | "), gunzip.destroyed);
}

// A stream cut short hands over what it could read and then fails.
async function short(): Promise<void> {
  const packed = gzipSync(body(50000));
  let read = 0;
  try {
    for await (const chunk of Readable.from([packed.subarray(0, 300)]).pipe(createGunzip())) {
      read += chunk.length;
    }
    console.log("short: ended");
  } catch (error) {
    const e = error as Failure;
    console.log("short:", read > 0, e.message, e.code, e.errno);
  }
}

// Given up with a reason, with none, and by leaving the loop.
async function destroyed(): Promise<void> {
  const first = createGunzip();
  const log: string[] = [];
  first.on("error", (error: Error) => log.push("error " + error.message));
  first.on("close", () => log.push("close"));
  first.destroy(new Error("given up"));
  log.push("after destroy");
  await closed(first);
  console.log("destroyed:", log.join(" | "), first.destroyed);

  const second = createGunzip();
  second.destroy(new Error("again"));
  try {
    for await (const chunk of second) console.log("never", chunk.length);
    console.log("ended");
  } catch (error) {
    console.log("walked after:", (error as Error).message);
  }

  const third = createInflate();
  third.on("close", () => console.log("closed quietly"));
  third.destroy();
  try {
    for await (const chunk of third) console.log("never", chunk.length);
    console.log("ended");
  } catch (error) {
    const e = error as Failure;
    console.log("premature:", e.code, e.message);
  }

  const fourth = createInflate({ chunkSize: 1024 });
  fourth.end(deflateSync(Buffer.from("x".repeat(100000))));
  let read = 0;
  for await (const chunk of fourth) {
    read += chunk.length;
    if (read > 3000) break;
  }
  console.log("left early:", read, fourth.destroyed);
}

// The options a stream reads, held to node's ranges in node's order.
function refused(label: string, make: () => unknown): void {
  try {
    make();
    console.log(label, "ok");
  } catch (error) {
    const e = error as Failure;
    console.log(label, e.name, e.code, e.message);
  }
}

async function main(): Promise<void> {
  await order();
  await drained();
  await flushed();
  await writtenAfterEnd();
  await broken();
  await short();
  await destroyed();
  refused("chunk 10:", () => createGzip({ chunkSize: 10 }));
  refused("chunk 64:", () => createGzip({ chunkSize: 64 }));
  refused("chunk Infinity:", () => createGzip({ chunkSize: Infinity }));
  refused("mark -1:", () => createGzip({ highWaterMark: -1 } as object));
  refused("read mark 1.5:", () => createGzip({ readableHighWaterMark: 1.5 } as object));
  refused("write mark -2:", () => createGzip({ writableHighWaterMark: -2 } as object));
  refused("both marks:", () => createGzip({ highWaterMark: 10, readableHighWaterMark: -1 } as object));
  refused("level before chunk:", () => createGzip({ level: 99, chunkSize: 1 }));
  refused("chunk before bound:", () => createGzip({ chunkSize: 1, maxOutputLength: 0 }));
  refused("bound before mark:", () => createGzip({ maxOutputLength: 0, highWaterMark: -1 } as object));
  refused("one-shot chunk:", () => gzipSync(body(10), { chunkSize: 1 }));
  refused("one-shot mark:", () => gzipSync(body(10), { highWaterMark: -1 } as object));
  refused("one-shot sized:", () => gzipSync(body(10), { chunkSize: 64, highWaterMark: 16 } as object));
}
main();
