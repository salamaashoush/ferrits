// The other three quarters of the Streams Standard: what a writer puts in,
// the transform that is one of each back to back, and the three ways one
// stream reaches another.
//
// `examples/conformance/streams.ts` is the readable half on its own. This is
// the half that only exists once something can be written to, and every case
// here runs away from a socket so both engines can be asked the same question.
// What a stream over a connection adds is in `examples/extensions/serve.ts`
// and `backpressure.ts`.
//
// The rule most of the lines below turn on: a lock belongs to the handle that
// took it. A writer that has given its lock back is finished with, exactly as
// a reader is, and using it again is refused rather than quietly working
// because the stream is the same object it always was.

function bytesOf(text: string): Uint8Array {
  return new TextEncoder().encode(text);
}

// The buffer is named, which is what keeps `tsc` happy about the lines that
// write these into a `TextDecoderStream`: a bare `Uint8Array` is one over
// `ArrayBufferLike`, and what a `BufferSource` accepts is the narrower one.
// The width is storage here and a type argument means nothing, so it costs
// nothing to say.
function raw(vs: number[]): Uint8Array<ArrayBuffer> {
  const b = new Uint8Array(vs.length);
  for (let i = 0; i < vs.length; i++) b[i] = vs[i] ?? 0;
  return b;
}

// `for await` lives in a function because a module's top level cannot hold
// one here: `await` there drives the loop directly and `for await` needs a
// body to park in, which is a compile error naming it rather than an
// approximation.
async function text(s: ReadableStream<Uint8Array>): Promise<string> {
  const d = new TextDecoder();
  let out = "";
  for await (const chunk of s) out += d.decode(chunk);
  return out;
}

async function pieces(s: ReadableStream<string>): Promise<string> {
  let out = "";
  for await (const piece of s) out += "[" + piece + "]";
  return out;
}

// ------------------------------------------------------------- a sink

const seen: string[] = [];
const sink = new WritableStream<Uint8Array>({
  write(chunk: Uint8Array): void {
    seen.push(new TextDecoder().decode(chunk));
  },
  close(): void {
    seen.push("<close>");
  },
  abort(): void {
    seen.push("<abort>");
  },
});

console.log("locked before:", sink.locked);
const writer = sink.getWriter();
console.log("locked after:", sink.locked, "desired:", writer.desiredSize);
// Settles when the sink has room. A sink that answers immediately never
// queues, so this is now; what it buys is that a program written against a
// slow one is written the same way.
await writer.ready;
await writer.write(bytesOf("one "));
await writer.write(bytesOf("two"));

// A second writer while one is held is a `TypeError`, which is the whole
// reason the lock is observable: two writers interleaving chunks is a wrong
// answer rather than a missing feature.
try {
  sink.getWriter();
  console.log("second writer: unreachable");
} catch (e) {
  console.log("second writer refused:", e instanceof Error);
}

await writer.close();
await writer.closed;
console.log("wrote:", seen.join(","), "desired after close:", writer.desiredSize);

try {
  await writer.write(bytesOf("three"));
  console.log("write after close: unreachable");
} catch (e) {
  console.log("write after close refused:", e instanceof Error);
}

writer.releaseLock();
console.log("locked after release:", sink.locked);
try {
  await writer.write(bytesOf("four"));
  console.log("released write: unreachable");
} catch (e) {
  console.log("released write refused:", e instanceof Error);
}

// Aborting reaches the sink, which is what lets one that was holding
// something give it back.
const abandoned = new WritableStream<Uint8Array>({
  write(): void {},
  abort(): void {
    seen.push("<aborted>");
  },
});
await abandoned.abort();
console.log("after abort:", seen.join(","));

// --------------------------------------------------------------- piping

// Everything one stream has, into a sink, settling when the source has run out
// and the sink has been told. Both ends are locked for the length of it and
// unlocked on the way out, which is what makes it something a program can do
// twice.
const collected: string[] = [];
const target = new WritableStream<Uint8Array>({
  write(chunk: Uint8Array): void {
    collected.push(new TextDecoder().decode(chunk));
  },
  close(): void {
    collected.push("<end>");
  },
});
const feed = new ReadableStream<Uint8Array>({
  start(c): void {
    c.enqueue(bytesOf("x"));
    c.enqueue(bytesOf("y"));
    c.close();
  },
});
await feed.pipeTo(target);
console.log("piped:", collected.join(","));
console.log("unlocked after:", feed.locked, target.locked);

// ------------------------------------------------------------ a transform

// A transform whose two halves carry different things, which is what the
// encoding streams are and what `pipeThrough` is checked over here.
const lines = new TransformStream<Uint8Array, string>({
  transform(chunk, c): void {
    c.enqueue(new TextDecoder().decode(chunk) + ";");
  },
});
const numbered = new ReadableStream<Uint8Array>({
  start(c): void {
    c.enqueue(bytesOf("one"));
    c.enqueue(bytesOf("two"));
    c.close();
  },
});
console.log("through:", await pieces(numbered.pipeThrough(lines)));

// A transformer is a `write` and an `enqueue` with something in between, and
// the controller it enqueues through is the readable half under a second type.
const upper = new TransformStream<Uint8Array, Uint8Array>({
  transform(chunk, c): void {
    const s = new TextDecoder().decode(chunk);
    c.enqueue(new TextEncoder().encode(s.toUpperCase()));
  },
  flush(c): void {
    c.enqueue(new TextEncoder().encode("!"));
  },
});
const words = new ReadableStream<Uint8Array>({
  start(c): void {
    c.enqueue(bytesOf("hello "));
    c.enqueue(bytesOf("world"));
    c.close();
  },
});
console.log("transformed:", await text(words.pipeThrough(upper)));

// The two halves are the objects a program holds, and either one on its own is
// enough: writing into the writable is what makes the readable produce.
//
// The reading starts before the writing and is awaited after it, which is not
// style: a transform's readable holds one chunk, so the second `write` does
// not settle until something has taken the first. A program that writes two
// and only then reads waits for itself.
const halves = new TransformStream<Uint8Array, Uint8Array>({
  transform(chunk, c): void {
    c.enqueue(chunk);
  },
});
const reading = text(halves.readable);
const into = halves.writable.getWriter();
await into.write(bytesOf("through "));
await into.write(bytesOf("the middle"));
await into.close();
console.log("halves:", await reading);

// ------------------------------------------------------------------- tee

// Two branches over one source, and each reads everything: the chunk goes to
// both rather than being split between them.
const shared = new ReadableStream<Uint8Array>({
  start(c): void {
    c.enqueue(bytesOf("both "));
    c.enqueue(bytesOf("halves"));
    c.close();
  },
});
const [left, right] = shared.tee();
console.log("locked after tee:", shared.locked);
console.log("left:", await text(left));
console.log("right:", await text(right));

// Giving up on one branch leaves the other reading everything, which is what
// makes a tee worth having over reading twice.
//
// The cancel is not awaited, and that is the standard rather than an omission:
// a branch's cancel settles only once *both* branches have given up, because
// until then the source is still being read on the other one's behalf.
// Awaiting it here waits for the reader below to give up, which it never does.
const partial = new ReadableStream<Uint8Array>({
  start(c): void {
    c.enqueue(bytesOf("kept"));
    c.close();
  },
});
const [dropped, held] = partial.tee();
const givenUp = dropped.cancel();
console.log("one branch cancelled, the other:", await text(held));
// And once the second one gives up too, the first one's cancel is done.
await held.cancel();
await givenUp;
console.log("both branches cancelled");

// -------------------------------------------------------- encoding streams

// `TextDecoderStream` is the decoder with the chunked path turned on, which is
// the whole reason it exists: a code point split across two chunks comes out
// once and whole rather than as two replacement characters.
const decoder = new TextDecoderStream();
console.log(
  "encoding:", decoder.encoding,
  "fatal:", decoder.fatal,
  "ignoreBOM:", decoder.ignoreBOM,
);
// Written in through the writable half rather than piped in, and that is
// TypeScript rather than taste: a `TextDecoderStream` writes `BufferSource`
// and a `ReadableStream<Uint8Array>` pipes `Uint8Array`, which `pipeThrough`
// will not line up. Writing the chunks is the same path with the same three
// calls in it. `pipeThrough` itself is held above, over a transform whose two
// halves a program named.
const decoded = pieces(decoder.readable);
const feeding = decoder.writable.getWriter();
await feeding.write(raw([0xe2, 0x82]));
await feeding.write(raw([0xac, 0x41]));
await feeding.close();
console.log("decoded:", await decoded);

// A sequence that never completes is one replacement character at the end of
// the stream, which is what the final decode is for.
const truncated = new TextDecoderStream();
const rest = pieces(truncated.readable);
const cutting = truncated.writable.getWriter();
await cutting.write(raw([0x41, 0xe2, 0x82]));
await cutting.close();
console.log("truncated:", await rest);

// And back the other way, so a stream of strings becomes a stream of bytes.
const encoder = new TextEncoderStream();
console.log("encoding:", encoder.encoding);
const strings = new ReadableStream<string>({
  start(c): void {
    c.enqueue("round ");
    c.enqueue("trip");
    c.close();
  },
});
console.log("encoded:", await text(strings.pipeThrough(encoder)));

// A source that failed. `pipeTo` rejects and `pipeThrough` carries the failure
// into the readable half it answered, which is where the program is looking.
// Reading whether the read settled rather than which way it settled made both
// of those look like a source that had ended: the first resolved and the
// second left a readable nothing was ever going to fill.
const failedSource = new ReadableStream<Uint8Array>({
  start(c): void { c.error("the source failed"); },
});
try {
  await failedSource.pipeTo(new WritableStream<Uint8Array>({ write(): void {} }));
  console.log("pipeTo over a failed source: resolved");
} catch {
  console.log("pipeTo over a failed source: rejected");
}

const halfway = new ReadableStream<string>({
  start(c): void {
    c.enqueue("hi");
    c.error("the source failed halfway");
  },
});
try {
  console.log("through:", await text(halfway.pipeThrough(new TextEncoderStream())));
} catch {
  console.log("pipeThrough over a failed source: rejected");
}

export {};
