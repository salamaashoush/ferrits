// A compression stream and its inverse, made and dropped every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/compression_streams.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. What this
// measures is the persistent zlib stream behind the transform: it is the
// codec's, held by the sink, and the sink goes when the writable half does.
// The one that is easy to get wrong is the failing turn, where the readable
// half is errored rather than closed and the finish never ran.

const TURNS = Number(process.argv[2] ?? "500");

async function collect(s: ReadableStream<Uint8Array>): Promise<number> {
  let n = 0;
  for await (const chunk of s) n += chunk.length;
  return n;
}

async function through(
  writable: WritableStream<Uint8Array<ArrayBuffer>>,
  readable: ReadableStream<Uint8Array>,
  input: Uint8Array<ArrayBuffer>,
): Promise<number> {
  const reading = collect(readable);
  const w = writable.getWriter();
  // Both are awaited whichever fails, because both reject: a rejection nobody
  // took is fatal here exactly as it is in node.
  let failed = false;
  try { await w.write(input); } catch { failed = true; }
  try { await reading; } catch { failed = true; }
  return failed ? -1 : 0;
}

const plain = new Uint8Array(new ArrayBuffer(64));
for (let i = 0; i < plain.length; i++) plain[i] = i & 0x0f;

let bytes = 0;
for (let i = 0; i < TURNS; i++) {
  const cs = new CompressionStream("gzip");
  const w = cs.writable.getWriter();
  const reading = collect(cs.readable);
  await w.write(plain);
  await w.close();
  bytes += await reading;
}
console.log(bytes > 0);

// A turn that fails, so the sink is dropped with the stream errored rather
// than closed and the codec's finish never runs.
const junk = new Uint8Array(new ArrayBuffer(3));
junk.set([1, 2, 3], 0);
let refused = 0;
for (let i = 0; i < TURNS; i++) {
  const ds = new DecompressionStream("gzip");
  if (await through(ds.writable, ds.readable, junk) < 0) refused++;
}
console.log(refused === TURNS);

// One where nothing ever reads the readable half, so the transform is dropped
// with chunks still queued on it.
for (let i = 0; i < TURNS; i++) {
  const cs = new CompressionStream("deflate-raw");
  const w = cs.writable.getWriter();
  await w.write(plain);
  await w.close();
}
console.log("dropped unread");
