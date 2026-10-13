// `node:zlib`'s options written out under an assertion, parentheses or
// `satisfies`.
//
// The options are read where the call wrote them, so that each is a number the
// runtime takes and a name it does not read is refused while compiling. An
// assertion changes what the argument's type says and none of what was
// written: `{ level: 9 } as object` is typed `object`, which names no field,
// and is still `{ level: 9 }` on the page. Each call here has to read its
// options through whatever is wrapped around them, and what proves it did is
// the option taking effect: the level changing the size, the bound refusing
// the answer, and a value out of range being the `RangeError` node throws.
import {
  createGzip,
  deflateRawSync,
  deflateSync,
  gunzipSync,
  gzipSync,
  inflateRawSync,
  inflateSync,
} from "node:zlib";

interface Tuning {
  level?: number;
}

let text = "";
for (let i = 0; i < 200; i++) text += "the quick brown fox jumps over the lazy dog " + (i % 7) + " ";
const bytes = new TextEncoder().encode(text);
const dec = new TextDecoder();

// Stored, which is the one level whose size is the format's and not the
// library's: the input plus a header, a trailer and five bytes a block.
const stored = gzipSync(bytes, { level: 0 });
const packed = gzipSync(bytes, { level: 9 });
console.log("written plainly:", stored.length > bytes.length, packed.length < bytes.length);

const asObject = gzipSync(bytes, { level: 0 } as object);
const inParens = gzipSync(bytes, ({ level: 0 }));
const satisfied = gzipSync(bytes, { level: 0 } satisfies Tuning);
const asTuning = gzipSync(bytes, { level: 0 } as Tuning);
const both = gzipSync(bytes, (({ level: 0 } satisfies Tuning) as object));
console.log(
  "level read through:",
  asObject.length === stored.length,
  inParens.length === stored.length,
  satisfied.length === stored.length,
  asTuning.length === stored.length,
  both.length === stored.length,
);

// The other framings share the reader, and so does the inflating half.
const zlibStored = deflateSync(bytes, { level: 0 } as object);
const rawStored = deflateRawSync(bytes, { level: 0 } as object);
console.log("framings:", zlibStored.length === stored.length - 12, rawStored.length === stored.length - 18);
console.log(
  "round trips:",
  dec.decode(gunzipSync(asObject, { maxOutputLength: bytes.length } as object)) === text,
  dec.decode(inflateSync(zlibStored, ({ maxOutputLength: bytes.length }))) === text,
  dec.decode(inflateRawSync(rawStored, { maxOutputLength: bytes.length } satisfies object)) === text,
);

// A bound the answer does not fit is still the bound.
function outcome(run: () => Uint8Array): string {
  try {
    return "ok " + run().length;
  } catch (error) {
    const e = error as { name?: string; code?: string; message?: string };
    return e.name + " " + e.code + " " + e.message;
  }
}
console.log("bounded:", outcome(() => gunzipSync(packed, { maxOutputLength: 100 } as object)));
console.log("out of range:", outcome(() => gzipSync(bytes, { level: 10 } as object)));
console.log("left to the default:", outcome(() => gzipSync(bytes, { level: undefined } as object)).startsWith("ok"));

// A value that is not a literal is read the same way.
const level = bytes.length > 100 ? 0 : 9;
console.log("a computed level:", gzipSync(bytes, { level } as object).length === stored.length);

// The stream factories take the same object the same way.
const stream = createGzip({ level: 9 } as object);
console.log("a stream:", stream.bytesWritten);
