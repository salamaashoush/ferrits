// `CompressionStream` and `DecompressionStream`, whose three format names are
// the three framings `node:zlib` already takes: `gzip` is the member with its
// header and trailer, `deflate` is the zlib wrapper that node's name for it
// hides, and `deflate-raw` is neither.
//
// What is printed is never the compressed bytes. zlib-ng and zlib agree on
// what a stream means and not on which of the several valid encodings they
// write, so a byte count would compare the two libraries rather than the two
// programs. What every engine has to agree on is that the round trip is the
// identity, and that a stream one of them wrote reads here.
//
// The format has to be written out at the call. A computed one has no
// decidable class, and refusing it is a compile error naming it rather than a
// throw somewhere later.

// Written in through the writable half rather than piped in, and that is
// TypeScript rather than taste: these write `BufferSource` and a
// `ReadableStream<Uint8Array>` pipes `Uint8Array`, which `pipeThrough` will
// not line up. The same reason `examples/conformance/stream_pipes.ts` writes
// into a `TextDecoderStream` rather than piping into one.
//
// The buffer is named for the same reason: a bare `Uint8Array` is one over
// `ArrayBufferLike`, and what a `BufferSource` accepts is the narrower one.
async function through(
  writable: WritableStream<Uint8Array<ArrayBuffer>>,
  readable: ReadableStream<Uint8Array>,
  input: Uint8Array<ArrayBuffer>,
): Promise<Uint8Array<ArrayBuffer>> {
  const w = writable.getWriter();
  // Every one of the three is caught before anything is awaited. A stream
  // that refuses its input rejects both halves, and a rejection nobody is
  // holding when the other one throws takes the process down before the
  // `catch` around this call can run.
  let failed = false;
  const reading = collect(readable).catch((): Uint8Array<ArrayBuffer> => {
    failed = true;
    return new Uint8Array(new ArrayBuffer(0));
  });
  await w.write(input).catch((): void => { failed = true; });
  await w.close().catch((): void => { failed = true; });
  const out = await reading;
  if (failed) throw new Error("the stream refused what it was given");
  return out;
}

async function collect(s: ReadableStream<Uint8Array>): Promise<Uint8Array<ArrayBuffer>> {
  const parts: Uint8Array[] = [];
  let total = 0;
  for await (const chunk of s) {
    parts.push(chunk);
    total += chunk.length;
  }
  const out = new Uint8Array(new ArrayBuffer(total));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

function raw(text: string): Uint8Array<ArrayBuffer> {
  const from = new TextEncoder().encode(text);
  const out = new Uint8Array(new ArrayBuffer(from.length));
  out.set(from, 0);
  return out;
}

const line = "the quick brown fox jumps over the lazy dog, and does it again";
const plain = raw(line);

const gzip = new CompressionStream("gzip");
const gz = await through(gzip.writable, gzip.readable, plain);
const zlib = new CompressionStream("deflate");
const zl = await through(zlib.writable, zlib.readable, plain);
const rawer = new CompressionStream("deflate-raw");
const rw = await through(rawer.writable, rawer.readable, plain);
console.log("smaller:", gz.length < plain.length, zl.length < plain.length, rw.length < plain.length);
// The two headers, which are the whole difference between the three names and
// are the same bytes in every implementation.
console.log("gzip magic:", gz[0], gz[1], gz[2]);
console.log("zlib header:", zl[0], zl[1]);

const dec = new TextDecoder();
const ungzip = new DecompressionStream("gzip");
console.log("gzip round trip:",
  dec.decode(await through(ungzip.writable, ungzip.readable, gz)) === line);
const unzlib = new DecompressionStream("deflate");
console.log("deflate round trip:",
  dec.decode(await through(unzlib.writable, unzlib.readable, zl)) === line);
const unraw = new DecompressionStream("deflate-raw");
console.log("raw round trip:",
  dec.decode(await through(unraw.writable, unraw.readable, rw)) === line);

// The bytes node's own `CompressionStream("gzip")` wrote for "hello hello
// hello hello", which is what says this reads a stream it did not write.
const written = new Uint8Array(new ArrayBuffer(28));
written.set([
  0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03,
  0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x27, 0x01,
  0xe3, 0x51, 0x3d, 0x8d, 0x17, 0x00, 0x00, 0x00,
], 0);
const reading = new DecompressionStream("gzip");
console.log("read what node wrote:",
  dec.decode(await through(reading.writable, reading.readable, written)));

// Nothing in is still a stream: gzip writes its header and trailer whatever it
// was given, and reading them back gives nothing.
const empty = new CompressionStream("gzip");
const nothing = await through(empty.writable, empty.readable, new Uint8Array(new ArrayBuffer(0)));
const back = new DecompressionStream("gzip");
console.log("empty:", nothing.length > 0,
  dec.decode(await through(back.writable, back.readable, nothing)) === "");

// Input that stopped short of the trailer is an error rather than a short
// answer: what came back is a prefix of something.
const short = new Uint8Array(new ArrayBuffer(14));
short.set(written.subarray(0, 14), 0);
try {
  const cut = new DecompressionStream("gzip");
  await through(cut.writable, cut.readable, short);
  console.log("truncated: read");
} catch {
  console.log("truncated: refused");
}
const junk = new Uint8Array(new ArrayBuffer(3));
junk.set([1, 2, 3], 0);
try {
  const bad = new DecompressionStream("gzip");
  await through(bad.writable, bad.readable, junk);
  console.log("garbage: read");
} catch {
  console.log("garbage: refused");
}

export {};
