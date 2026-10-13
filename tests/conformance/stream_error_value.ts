// A stream that fails keeps what it failed with, and that is the value its
// source handed `controller.error` rather than a sentence about it.
//
// The Streams Standard calls it the stored error and hands it to everything
// that asks from then on: every read still waiting and every later one, the
// reader's `closed`, a `for await` over the stream, a `pipeTo` and the sink it
// was piping into, the far end of a `pipeThrough`, both branches of a `tee`,
// and a `Response` reading the stream as its body. An `Error` arrives as the
// object it was, class and fields and all, and a value that is not an `Error`
// arrives as itself: a string is still a string.
//
// The writable half is the same rule from the other end, and so is a
// transformer erroring the readable half it enqueues through.

class Gone extends Error {
  code: number;
  constructor(message: string, code: number) {
    super(message);
    this.name = "Gone";
    this.code = code;
  }
}

function bytesOf(text: string): Uint8Array<ArrayBuffer> {
  return new TextEncoder().encode(text);
}

// What a rejection was, in a line. The identity is the claim, so the caller
// passes what it expects to get back.
function told(what: string, got: unknown, want: unknown): void {
  const kind = got instanceof Gone
    ? "Gone(" + got.message + ", " + got.code + ")"
    : got instanceof Error
      ? got.name + "(" + got.message + ")"
      : typeof got + " " + String(got);
  console.log(what + ":", kind, "same value:", got === want);
}

async function rejection(p: Promise<unknown>): Promise<unknown> {
  try {
    await p;
  } catch (e) {
    return e;
  }
  return "it resolved";
}

// ------------------------------------------------------- what a read is told

const boom = new Gone("the source is gone", 7);

async function reads(): Promise<void> {
  // Failed before anything read. Every read is the same value, and so is
  // `closed`, however many times either is asked.
  const early = new ReadableStream<Uint8Array>({
    start(c): void {
      c.enqueue(bytesOf("never read"));
      c.error(boom);
    },
  });
  const reader = early.getReader();
  told("first read", await rejection(reader.read()), boom);
  told("second read", await rejection(reader.read()), boom);
  told("closed", await rejection(reader.closed), boom);

  // Failed with reads already waiting, which are answered in the order they
  // asked and all with the one value.
  const held: ReadableStreamDefaultController<Uint8Array>[] = [];
  const late = new ReadableStream<Uint8Array>({
    start(c): void {
      held.push(c);
    },
  });
  const waiting = late.getReader();
  const one = rejection(waiting.read());
  const two = rejection(waiting.read());
  const shut = rejection(waiting.closed);
  held[0]?.error(boom);
  told("waiting read", await one, boom);
  told("read behind it", await two, boom);
  told("closed while waiting", await shut, boom);

  // A reason that is not an `Error` is the value it was.
  const text = new ReadableStream<string>({
    start(c): void {
      c.error("a plain string");
    },
  });
  told("string reason", await rejection(text.getReader().read()), "a plain string");

  const count = new ReadableStream<string>({
    start(c): void {
      c.error(404);
    },
  });
  told("number reason", await rejection(count.getReader().read()), 404);

  const nothing = new ReadableStream<string>({
    start(c): void {
      c.error();
    },
  });
  told("no reason", await rejection(nothing.getReader().read()), undefined);

  // An error is over: a second one changes nothing, and neither does closing.
  const twice = new ReadableStream<string>({
    start(c): void {
      c.error(boom);
      c.error("a second reason");
    },
  });
  told("the first reason stays", await rejection(twice.getReader().read()), boom);
}

// ---------------------------------------------------------- what a loop sees

async function loops(): Promise<void> {
  let at = 0;
  const partway = new ReadableStream<string>({
    pull(c): void {
      at++;
      if (at === 3) c.error(boom);
      else c.enqueue("chunk " + at);
    },
  });
  const seen: string[] = [];
  try {
    for await (const chunk of partway) seen.push(chunk);
    console.log("loop: unreachable");
  } catch (e) {
    told("loop after " + seen.join(", "), e, boom);
  }
}

// ------------------------------------------------------- what a pipe carries

async function pipes(): Promise<void> {
  const events: string[] = [];
  const source = new ReadableStream<Uint8Array>({
    start(c): void {
      c.error(boom);
    },
  });
  const sink = new WritableStream<Uint8Array>({
    write(): void {
      events.push("write");
    },
    close(): void {
      events.push("close");
    },
    abort(): void {
      events.push("abort");
    },
  });
  told("pipeTo", await rejection(source.pipeTo(sink)), boom);
  console.log("the sink was told:", events.join(","), "unlocked:", source.locked, sink.locked);
  // The sink failed with it too, so that is what writing to it now answers.
  const after = sink.getWriter();
  told("write after the pipe", await rejection(after.write(bytesOf("late"))), boom);
  told("the sink's closed", await rejection(after.closed), boom);

  // Through a transform the failure comes out of the readable half, which is
  // where the program is looking.
  const feed = new ReadableStream<Uint8Array>({
    start(c): void {
      c.enqueue(bytesOf("one"));
      c.error(boom);
    },
  });
  const upper = new TransformStream<Uint8Array, string>({
    transform(chunk, c): void {
      c.enqueue(new TextDecoder().decode(chunk).toUpperCase());
    },
  });
  told("pipeThrough", await rejection(feed.pipeThrough(upper).getReader().read()), boom);

  // Both branches of a tee fail with what the source failed with.
  const shared = new ReadableStream<Uint8Array>({
    start(c): void {
      c.error(boom);
    },
  });
  const [left, right] = shared.tee();
  told("left branch", await rejection(left.getReader().read()), boom);
  told("right branch", await rejection(right.getReader().read()), boom);
}

// ---------------------------------------------------- what a body rejects with

async function bodies(): Promise<void> {
  const failed = new ReadableStream<Uint8Array<ArrayBuffer>>({
    start(c): void {
      c.enqueue(bytesOf("partial"));
      c.error(boom);
    },
  });
  told("text() of a failed body", await rejection(new Response(failed).text()), boom);

  // One that fails part way through being read, which is the same value from
  // a stream that had more to say when the read began.
  let at = 0;
  const partway = new ReadableStream<Uint8Array<ArrayBuffer>>({
    pull(c): void {
      at++;
      if (at === 3) c.error("the body broke");
      else c.enqueue(bytesOf("piece " + at));
    },
  });
  const res = new Response(partway);
  told("arrayBuffer() part way", await rejection(res.arrayBuffer()), "the body broke");
  console.log("read as far as it went:", res.bodyUsed, at);

  // And the ordinary case beside them: a body still being produced when it is
  // asked for is read to its end.
  let made = 0;
  const whole = new ReadableStream<Uint8Array<ArrayBuffer>>({
    pull(c): void {
      made++;
      if (made > 3) c.close();
      else c.enqueue(bytesOf("<" + made + ">"));
    },
  });
  console.log("text() of a pulled body:", await new Response(whole).text());
}

// ------------------------------------------------------------- the writable

async function sinks(): Promise<void> {
  const events: string[] = [];
  const picky = new WritableStream<string>({
    write(chunk, c): void {
      events.push("write " + chunk);
      if (chunk === "bad") c.error(boom);
    },
    abort(): void {
      events.push("abort");
    },
  });
  const writer = picky.getWriter();
  await writer.write("good");
  // The sink took this one: it was the write in flight when the sink said the
  // stream was over, and the standard fulfils it.
  console.log("the erroring write:", await rejection(writer.write("bad")));
  told("the write after it", await rejection(writer.write("more")), boom);
  told("the writer's closed", await rejection(writer.closed), boom);
  told("the writer's ready", await rejection(writer.ready), boom);
  // A sink that errors its own stream is not told so back: `abort` is for a
  // stream somebody else gave up on.
  console.log("the sink saw:", events.join(","));

  const words = new WritableStream<string>({
    start(c): void {
      c.error("refused at the start");
    },
  });
  told("a sink errored in start", await rejection(words.getWriter().write("x")), "refused at the start");
}

// ------------------------------------------------------------ the transform

async function transforms(): Promise<void> {
  const strict = new TransformStream<string, string>({
    transform(chunk, c): void {
      if (chunk === "bad") c.error(boom);
      else c.enqueue(chunk + "!");
    },
  });
  const reader = strict.readable.getReader();
  const writer = strict.writable.getWriter();
  // Each read is asked for before the write that feeds it: a transform's
  // write waits for its readable half to have room, so a program that writes
  // and only then reads waits for itself.
  const first = reader.read();
  await writer.write("fine");
  const step = await first;
  console.log("through:", step.done, step.value);
  const next = rejection(reader.read());
  // The transformer took this chunk, so the write that carried it is
  // fulfilled, exactly as a sink's is.
  console.log("the erroring write:", await rejection(writer.write("bad")));
  told("the readable half", await next, boom);
  told("the writable half", await rejection(writer.write("after")), boom);
  told("the writable half's closed", await rejection(writer.closed), boom);

  // A transformer that errors its stream before it has been handed a chunk
  // has still ended both halves, and a write into it is told why rather than
  // left waiting for room that will never come.
  const never = new TransformStream<string, string>({
    start(c): void {
      c.error("refused before the first chunk");
    },
    transform(): void {},
  });
  told(
    "writing to one errored in start",
    await rejection(never.writable.getWriter().write("x")),
    "refused before the first chunk",
  );
  told(
    "reading from it",
    await rejection(never.readable.getReader().read()),
    "refused before the first chunk",
  );

  // Terminating is the other way a transformer ends its stream. The readable
  // half closes, and the writable half fails with an error of the standard's
  // own rather than one the program chose.
  const cut = new TransformStream<string, string>({
    transform(chunk, c): void {
      c.enqueue(chunk);
      c.terminate();
    },
  });
  const out = cut.readable.getReader();
  const into = cut.writable.getWriter();
  const last = out.read();
  console.log("the terminating write:", await rejection(into.write("last")));
  const got = await last;
  const end = await out.read();
  console.log("read:", got.value, "then done:", end.done);
  const refused = await rejection(into.write("more"));
  console.log(
    "a write after terminate:",
    refused instanceof TypeError,
    refused instanceof Error ? refused.message : "",
  );
}

await reads();
await loops();
await pipes();
await bodies();
await sinks();
await transforms();

export {};
