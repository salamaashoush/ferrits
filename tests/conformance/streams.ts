// bun-diverges: bun writes its own sentence for each of the four terminal-state
// refusals at the end of this file, where node writes one for all of them.
// Node is the reference the contract names.
//
// `ReadableStream`, which WinterTC requires and which four surfaces are
// defined in terms of rather than merely returning: `Request.body` and
// `Response.body`, the encoding streams, `fetch`, and TC55's `Socket`.
//
// A `Response` is where the whole of it can be checked without a socket, so
// both engines run this and the comparison is byte for byte. What a stream
// over a connection adds is the part no engine can be asked about here: the
// chunks arrive as the client sends them and a consumer that stops reading
// stops the reads. `examples/extensions/serve.ts` and `backpressure.ts` are
// where those two are held.
//
// The rule that decides most of the lines below: holding a stream is not
// reading one. `bodyUsed` stays false until something has been taken out of
// it, and a lock is what stops two consumers taking alternate chunks.

// `for await` is what consuming a stream takes, and it lives in a function
// because a module's top level cannot hold one here: `await` there drives the
// loop directly and `for await` needs a body to park, which is a compile error
// naming it rather than an approximation.
async function drain(s: ReadableStream<Uint8Array>): Promise<number> {
  let bytes = 0;
  for await (const chunk of s) bytes += chunk.length;
  return bytes;
}

// The same, decoded, which is what most of the cases below want to print.
async function text(s: ReadableStream<Uint8Array>): Promise<string> {
  const d = new TextDecoder();
  let out = "";
  for await (const chunk of s) out += d.decode(chunk);
  return out;
}

function show(b: Uint8Array): string {
  let out = "";
  for (const v of b) out += (out.length > 0 ? "," : "") + v;
  return out;
}

// ---------------------------------------------------------- a body is a stream

const message = new Response("hello there");
console.log("used before:", message.bodyUsed);
const body = message.body;
if (body === null) {
  console.log("unreachable: a string body is a stream");
} else {
  // Taking it disturbs nothing, which is what the standard says and what makes
  // `bodyUsed` a question worth asking after this line rather than before it.
  console.log("used after taking it:", message.bodyUsed, "locked:", body.locked);
  const bytes = await drain(body);
  console.log("bytes:", bytes, "used after reading:", message.bodyUsed);
}

// A message with no body at all has no stream, which is the difference a
// program can act on: `bodyUsed` is false for both.
console.log("no body:", new Response().body === null);

// ------------------------------------------------------------------ the reader

const counted = new Response("one two");
const stream = counted.body;
if (stream === null) {
  console.log("unreachable: a string body is a stream");
} else {
  const reader = stream.getReader();
  console.log("locked:", stream.locked);
  // A second reader while one is held is a `TypeError`, which is the whole
  // reason the lock is observable: two consumers taking alternate chunks is a
  // wrong answer rather than a missing feature.
  try {
    stream.getReader();
    console.log("second reader: unreachable");
  } catch (e) {
    console.log("second reader refused:", e instanceof Error);
  }
  let total = 0;
  for (;;) {
    const step = await reader.read();
    if (step.done) break;
    total += step.value === undefined ? 0 : step.value.length;
  }
  console.log("read:", total);
  reader.releaseLock();
  console.log("locked after release:", stream.locked);
  // A reader that has given its lock back is finished with, and using it again
  // is refused rather than quietly working because the stream is the same
  // object it always was.
  try {
    await reader.read();
    console.log("released read: unreachable");
  } catch (e) {
    console.log("released read refused:", e instanceof Error);
  }
}

// ------------------------------------------------------------------ cancelling

const dropped = new Response("this is not read");
const rest = dropped.body;
if (rest === null) {
  console.log("unreachable: a string body is a stream");
} else {
  await rest.cancel();
  console.log("cancelled, used:", dropped.bodyUsed);
  // A cancelled stream is over, so the next step is the end rather than a
  // chunk of what was thrown away.
  const after = rest.getReader();
  const step = await after.read();
  console.log("after cancel:", step.done, step.value === undefined);
}

// --------------------------------------------------- what a chunk actually is

const bytes = new Response("hi");
const raw = bytes.body;
if (raw === null) {
  console.log("unreachable: a string body is a stream");
} else {
  const reader = raw.getReader();
  const step = await reader.read();
  console.log("chunk:", step.done, step.value === undefined ? "" : show(step.value));
}

// -------------------------------------------------- a body that is a stream

// A response built from another one's body, which is the shape that makes a
// large answer not a large allocation: over a connection nothing holds more of
// it than one chunk, and there is no length to declare, so it goes out
// chunked. `examples/extensions/serve.ts` is where that half is held.
const source = new Response("relayed").body;
if (source === null) {
  console.log("unreachable: a string body is a stream");
} else {
  const relay = new Response(source);
  console.log("relay used before:", relay.bodyUsed);
  console.log("relayed:", await relay.text());
  console.log("relay used after:", relay.bodyUsed);
}

// -------------------------------------------------- a stream a program makes

// `new ReadableStream({ start, pull, cancel })`. The source is an object
// literal whose fields are functions, written out at the call: the names are
// read there, so a field this does not have is a compile error naming it, and
// each function is checked against the signature the standard gives it.

function bytesOf(text: string): Uint8Array {
  return new TextEncoder().encode(text);
}

// Everything up front, which is what `start` is for.
const eager = new ReadableStream({
  start(c): void {
    c.enqueue(bytesOf("one"));
    c.enqueue(bytesOf("two"));
    c.close();
  },
});
console.log("eager:", await text(eager));

// A chunk at a time, asked for when the consumer has room, which is what
// `pull` is for: nothing is built until something reads.
let made = 0;
const lazy = new ReadableStream({
  pull(c): void {
    made++;
    if (made > 3) {
      c.close();
      return;
    }
    c.enqueue(bytesOf("<" + made + ">"));
  },
});
console.log("lazy:", await text(lazy));
console.log("asked:", made);

// An `async pull` is refused by name rather than called and hoped about. A
// source that may or may not answer a promise has no one calling convention:
// `void` and `Promise<void>` do not agree about whether anything comes back,
// so calling one as the other reads a return register nobody wrote. That is
// what `Awaitable` gets away with for `serve`'s handler, where both arms
// answer a pointer, and what it cannot get away with here.

// `closed` settles when the stream does, which is what a consumer holding a
// reader waits on rather than reading until the end itself.
const finishing = new ReadableStream({
  start(c): void {
    c.enqueue(bytesOf("all of it"));
    c.close();
  },
});
const watcher = finishing.getReader();
await watcher.read();
await watcher.closed;
console.log("closed settled");

// How much the consumer has room for. The default strategy counts chunks and
// its mark is one, so a source that has enqueued one is told to stop; a
// strategy written out at the call is how a program asks for more.
const paced = new ReadableStream({
  start(c): void {
    console.log("room at the start:", c.desiredSize);
    c.enqueue(bytesOf("a"));
    console.log("room after one:", c.desiredSize);
  },
}, { highWaterMark: 3 });
const pacedReader = paced.getReader();
await pacedReader.read();
pacedReader.releaseLock();

// A source that has closed its stream and then enqueues is a `TypeError`
// rather than a chunk quietly dropped: the source has got its own state wrong
// and the standard says to stop.
const shut = new ReadableStream({
  start(c): void {
    c.close();
    try {
      c.enqueue(bytesOf("late"));
      console.log("enqueue after close: unreachable");
    } catch (e) {
      console.log("enqueue after close refused:", e instanceof Error);
    }
    try {
      c.close();
      console.log("second close: unreachable");
    } catch (e) {
      console.log("second close refused:", e instanceof Error);
    }
  },
});
console.log("shut:", await text(shut));

// Giving up on a stream reaches the source, which is what lets one that was
// producing something stop.
let stopped = false;
const endless = new ReadableStream({
  pull(c): void {
    c.enqueue(bytesOf("x"));
  },
  cancel(): void {
    stopped = true;
  },
});
const one = endless.getReader();
const step = await one.read();
console.log("took one:", step.done, step.value === undefined ? 0 : step.value.length);
one.releaseLock();
await endless.cancel();
console.log("cancel reached the source:", stopped);

// A stream named without a type argument, which every stream in `lib.dom`
// allows: `ReadableStream<R = any>` and the six beside it. The default here is
// `Uint8Array` rather than the `unknown` an unconstrained `= any` reads as
// elsewhere, because a stream's chunk type is a representation and the two a
// stream carries are bytes and strings; `unknown` resolves to a stream no
// value can be, so the annotation names a type nothing satisfies and the
// refusal moves a line later. Bytes are what `Response.body` is and what
// `new Response` takes.
async function countBytes(bare: ReadableStream): Promise<number> {
  const reader: ReadableStreamDefaultReader = bare.getReader();
  let n = 0;
  for (;;) {
    const step = await reader.read();
    if (step.done) {
      break;
    }
    n = n + step.value!.length;
  }
  return n;
}

const bare = new ReadableStream({
  start(c): void {
    c.enqueue(new Uint8Array([1, 2, 3]));
    c.enqueue(new Uint8Array([4]));
    c.close();
  },
});
console.log("bare stream bytes:", await countBytes(bare));

const bareBody = new Response(
  new ReadableStream({
    start(c): void {
      c.enqueue(new Uint8Array([104, 105]));
      c.close();
    },
  }),
);
console.log("bare stream body:", await bareBody.text());

// A writable that has reached a terminal state refuses everything, and it is
// one sentence for all of them: a second close, a close after an abort, and a
// write to either. Node answers a `TypeError`, and the name is what tells a
// program which error it caught.
const spent = new WritableStream<Uint8Array>({ write(): void {} });
const spentWriter = spent.getWriter();
await spentWriter.close();
async function refused(what: () => Promise<void>): Promise<string> {
  try {
    await what();
    return "resolved";
  } catch (e) {
    return (e as Error).name + ": " + (e as Error).message;
  }
}
console.log("close twice:", await refused(() => spentWriter.close()));
console.log("write after close:", await refused(() => spentWriter.write(new Uint8Array(1))));
const aborted = new WritableStream<Uint8Array>({ write(): void {} });
const abortedWriter = aborted.getWriter();
await abortedWriter.abort();
console.log("close after abort:", await refused(() => abortedWriter.close()));
const closedStream = new WritableStream<Uint8Array>({ write(): void {} });
await closedStream.close();
console.log("stream close twice:", await refused(() => closedStream.close()));

export {};
