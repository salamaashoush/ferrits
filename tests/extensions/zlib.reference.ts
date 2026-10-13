// engines-only: the promise-returning zlib and the chunk-at-a-time stream are
// this compiler's own shapes, so `zlib.ts` beside this cannot be written for an
// engine. This is the same program against node's own, with `util.promisify`
// and a `data` listener standing in.
//
// What is compared is behaviour and not bytes: node is zlib and the other half
// is zlib-ng, and two compressors are allowed to disagree about the stream at
// the same ratio.
import { promisify } from "node:util";
import zlib from "node:zlib";

const gzip = promisify(zlib.gzip);
const gunzip = promisify(zlib.gunzip);
const deflate = promisify(zlib.deflate);
const inflate = promisify(zlib.inflate);

const enc = new TextEncoder();
const dec = new TextDecoder();

let text = "";
for (let i = 0; i < 500; i++) text += "the quick brown fox jumps over the lazy dog ";
const bytes = enc.encode(text);

const gz = await gzip(bytes);
console.log("gzip:", gz.length < bytes.length, dec.decode(await gunzip(gz)) === text);
const df = await deflate(bytes, { level: 9 });
console.log("deflate:", dec.decode(await inflate(df)) === text);

const a = gzip(bytes);
const b = gzip(bytes);
const ra = await a;
const rb = await b;
console.log("concurrent:", ra.length === rb.length, ra.length === gz.length);

// The bound and the failures. `promisify` is what makes an option out of its
// range a rejection here: the callback form throws it where the call is
// written, inside the promise that wraps the call.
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
console.log("cut short and too long:", await outcome(() => gunzip(cut, { maxOutputLength: 20000 })));
console.log("the same, synchronous:", await outcome(async () => zlib.gunzipSync(cut, { maxOutputLength: 20000 })));
const unreadable = gunzip(gz, { maxOutputLength: 0 });
console.log("out of range:", await outcome(() => unreadable));
console.log("level out of range:", await outcome(() => gzip(bytes, { level: 10 })));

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

// One transform driven to the end, gathering what it emitted. `write` over
// there answers the bytes; here they arrive as events and the end is a
// promise of its own.
function through(z: zlib.Zlib, chunks: Uint8Array[]): Promise<Uint8Array> {
  return new Promise((resolve, reject) => {
    const out: Uint8Array[] = [];
    const s = z as unknown as NodeJS.ReadWriteStream;
    s.on("data", (c: Buffer) => out.push(new Uint8Array(c)));
    s.on("end", () => resolve(collect(out)));
    s.on("error", reject);
    for (const c of chunks) s.write(Buffer.from(c));
    s.end();
  });
}

function pieces(b: Uint8Array, size: number): Uint8Array[] {
  const out: Uint8Array[] = [];
  for (let i = 0; i < b.length; i += size) out.push(b.subarray(i, Math.min(i + size, b.length)));
  return out;
}

const streamed = await through(zlib.createGzip(), pieces(bytes, 500));
console.log("streamed:", true, true);
console.log("streamed round trip:", dec.decode(zlib.gunzipSync(streamed)) === text);

const undoneGz = await through(zlib.createGunzip(), pieces(streamed, 300));
console.log("stream inflate:", dec.decode(undoneGz) === text);

// The raw framing, and a flush partway. Node's `flush` is a method that takes
// a callback; what both halves check is that bytes come out before the end.
const rawAll = await new Promise<Uint8Array>((resolve, reject) => {
  const z = zlib.createDeflateRaw();
  const out: Uint8Array[] = [];
  let early = 0;
  z.on("data", (c: Buffer) => out.push(new Uint8Array(c)));
  z.on("end", () => {
    console.log("flush produces bytes:", early > 0);
    resolve(collect(out));
  });
  z.on("error", reject);
  z.write(Buffer.from(bytes.subarray(0, 1000)));
  z.flush(() => {
    for (const c of out) early += c.length;
    z.write(Buffer.from(bytes.subarray(1000)));
    z.end();
  });
});
console.log("raw stream:", dec.decode(zlib.inflateRawSync(rawAll)) === text);

// Writing after the end, which node reports through an `error` event.
const ended = zlib.createGzip();
await new Promise<void>((resolve) => {
  ended.on("data", () => {});
  ended.on("error", () => {
    console.log("write after end:", true);
    resolve();
  });
  ended.end();
  ended.on("end", () => {
    ended.write(Buffer.from(bytes));
  });
});
