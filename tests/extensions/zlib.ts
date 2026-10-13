// The promise-returning and streaming halves of `node:zlib`, which are this
// compiler's own shapes over node's algorithms.
//
// Node's asynchronous zlib takes a callback and its streams are `Transform`s;
// here the first answers a promise and the second is an object fed a chunk at
// a time that hands back what came out. `zlib.reference.ts` beside this is the
// same program against node's own, with `util.promisify` and a `data` listener
// standing in, and `just conformance` requires the two to print the same thing.
//
// What is compared is behaviour and not bytes: this is zlib-ng and node is
// zlib, and two compressors are allowed to disagree about the stream at the
// same ratio.
import { gzip, gunzip, deflate, inflate, createGzip, createGunzip, createDeflateRaw,
         createInflateRaw, gzipSync, gunzipSync } from "node:zlib";

const enc = new TextEncoder();
const dec = new TextDecoder();

let text = "";
for (let i = 0; i < 500; i++) text += "the quick brown fox jumps over the lazy dog ";
const bytes = enc.encode(text);

// The promise-returning half, which runs on the threadpool.
const gz = await gzip(bytes);
console.log("gzip:", gz.length < bytes.length, dec.decode(await gunzip(gz)) === text);
const df = await deflate(bytes, { level: 9 });
console.log("deflate:", dec.decode(await inflate(df)) === text);

// Two at once, which is what the pool is for: both are in flight before either
// is awaited.
const a = gzip(bytes);
const b = gzip(bytes);
const ra = await a;
const rb = await b;
console.log("concurrent:", ra.length === rb.length, ra.length === gz.length);

// A bound on the answer, and what a rejection is told apart by: node's `code`,
// which is `ERR_BUFFER_TOO_LARGE` for an answer past the bound and a `Z_` name
// for a stream zlib refused, the library's own number beside it as `errno`.
async function outcome(run: () => Promise<Uint8Array>): Promise<string> {
  try {
    return `ok ${(await run()).length}`;
  } catch (error) {
    const e = error as { name?: string; code?: string; errno?: number; message?: string };
    return `${e.name} ${e.code} ${e.errno} ${e.message}`;
  }
}
const cut = gz.subarray(0, gz.length - 6);
console.log("bounded:", await outcome(() => gunzip(gz, { maxOutputLength: bytes.length })));
console.log("past the bound:", await outcome(() => gunzip(gz, { maxOutputLength: 100 })));
console.log("deflater bounded:", await outcome(() => gzip(bytes, { maxOutputLength: 5 })));
console.log("refused:", await outcome(() => gunzip(bytes)));
console.log("cut short:", await outcome(() => gunzip(cut)));
// Input that ends early under a bound it has passed by then. Node's callback
// form counts what its last step wrote before it learns the input is short,
// and its synchronous form learns first, so the two name different failures.
console.log("cut short and too long:", await outcome(() => gunzip(cut, { maxOutputLength: 20000 })));
console.log("the same, synchronous:", await outcome(async () => gunzipSync(cut, { maxOutputLength: 20000 })));
// An option out of its range is a rejection too, a promise having nothing
// else to fail through.
const unreadable = gunzip(gz, { maxOutputLength: 0 });
console.log("out of range:", await outcome(() => unreadable));
console.log("level out of range:", await outcome(() => gzip(bytes, { level: 10 })));

// The streaming half, fed in five-hundred-byte pieces.
function collect(parts: Uint8Array[]): Uint8Array {
  let n = 0;
  for (const p of parts) n += p.length;
  const out = new Uint8Array(n);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const pieces: Uint8Array[] = [];
const z = createGzip();
for (let i = 0; i < bytes.length; i += 500) {
  pieces.push(z.write(bytes.subarray(i, Math.min(i + 500, bytes.length))));
}
pieces.push(z.end());
const streamed = collect(pieces);
console.log("streamed:", z.ended, z.bytesWritten === bytes.length);
console.log("streamed round trip:", dec.decode(gunzipSync(streamed)) === text);

// And back the same way, which is what an HTTP body arriving in chunks is.
const back: Uint8Array[] = [];
const un = createGunzip();
for (let i = 0; i < streamed.length; i += 300) {
  back.push(un.write(streamed.subarray(i, Math.min(i + 300, streamed.length))));
}
back.push(un.end());
console.log("stream inflate:", dec.decode(collect(back)) === text);

// The raw framing through the stream, and a flush partway: a compressor holds
// a partial block for the ratio, and `flush` is how a caller says it needs the
// bytes now.
const rz = createDeflateRaw();
const first = rz.write(bytes.subarray(0, 1000));
const flushed = rz.flush();
console.log("flush produces bytes:", first.length + flushed.length > 0);
const rest = rz.write(bytes.subarray(1000));
const tail = rz.end();
const rawAll = collect([first, flushed, rest, tail]);
const ri = createInflateRaw();
const undone = collect([ri.write(rawAll), ri.end()]);
console.log("raw stream:", dec.decode(undone) === text);

// Writing after the end is an error rather than a quiet no-op.
try {
  z.write(bytes);
  console.log("never reached");
} catch (e) {
  console.log("write after end:", e instanceof Error);
}
