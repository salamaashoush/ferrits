// Every shape of stream built and dropped once a turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/streams.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. A stream is worth
// its own case for the reason a server is: none of these is one object, it is
// an object holding closures holding chunks, and a count that goes wrong on
// any of them is one leak per turn rather than one leak.
//
// Six shapes, and each of them is a place a reference can be dropped or kept
// twice:
//
//   a sink a program wrote, which holds three closures and is handed a chunk
//     per write that it must not keep.
//   a writer, which is a second object holding the lock and a promise per
//     write.
//   a transform, which is a readable, a writable and a sink between them, with
//     a closure the sink holds and a chunk that crosses from one half to the
//     other.
//   `pipeTo`, which holds both ends and a read in flight, and settles a
//     promise nobody else is holding.
//   `tee`, which is two branches over machinery neither of them can see, and
//     one chunk handed to both rather than copied.
//   the encoding streams, which are a transform with a decoder inside it and a
//     string per chunk rather than an array.

const TURNS = Number(process.argv[2] ?? "500");
const encoder = new TextEncoder();

function bytesOf(text: string): Uint8Array {
  return encoder.encode(text);
}

async function text(s: ReadableStream<Uint8Array>): Promise<string> {
  const d = new TextDecoder();
  let out = "";
  for await (const chunk of s) out += d.decode(chunk);
  return out;
}

async function pieces(s: ReadableStream<string>): Promise<number> {
  let n = 0;
  for await (const piece of s) n += piece.length;
  return n;
}

function source(parts: string[]): ReadableStream<Uint8Array> {
  return new ReadableStream({
    start(c): void {
      for (const p of parts) c.enqueue(bytesOf(p));
      c.close();
    },
  });
}

let written = 0;
let piped = 0;
let transformed = 0;
let teed = 0;
let decoded = 0;

for (let turn = 0; turn < TURNS; turn++) {
  // A sink and a writer, which is where a chunk handed over and a promise per
  // write both have to come back.
  const sink = new WritableStream<Uint8Array>({
    write(chunk: Uint8Array): void {
      written += chunk.length;
    },
  });
  const w = sink.getWriter();
  await w.write(bytesOf("one"));
  await w.write(bytesOf("two"));
  await w.close();
  w.releaseLock();

  // Everything one stream has into a sink, which holds both ends and a read in
  // flight for as long as it runs.
  const target = new WritableStream<Uint8Array>({
    write(chunk: Uint8Array): void {
      piped += chunk.length;
    },
  });
  await source(["a", "bb", "ccc"]).pipeTo(target);

  // A transform, whose chunk crosses from the writable half to the readable
  // one and is counted the whole way.
  const upper = new TransformStream<Uint8Array, Uint8Array>({
    transform(chunk, c): void {
      c.enqueue(chunk);
    },
    flush(c): void {
      c.enqueue(bytesOf("."));
    },
  });
  transformed += (await text(source(["x", "yy"]).pipeThrough(upper))).length;

  // Two branches over one source, each of which reads everything.
  const [left, right] = source(["shared"]).tee();
  teed += (await text(left)).length + (await text(right)).length;

  // A branch given up on while the other reads, which is the path where the
  // queue is thrown away rather than handed over.
  const [gone, kept] = source(["dropped"]).tee();
  const abandoned = gone.cancel();
  teed += (await text(kept)).length;
  await abandoned;

  // The encoding streams, which are a transform holding a decoder and a chunk
  // that is a string rather than an array.
  const decoder = new TextDecoderStream();
  const reading = pieces(decoder.readable);
  const feeding = decoder.writable.getWriter();
  await feeding.write(bytesOf("some text"));
  await feeding.close();
  decoded += await reading;
}

console.log(written, piped, transformed, teed, decoded);

export {};
