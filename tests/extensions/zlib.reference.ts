// engines-only: the promise-returning zlib is this compiler's own shape, so
// `zlib.ts` beside this cannot be written for an engine. This is the same
// program against node's own, with `util.promisify` standing in.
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
