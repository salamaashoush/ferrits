// A stream waiting on its source, and a stream that failed, built and dropped
// once a turn.
//
//   ./target/release/ferrits build --stats tests/leaks/stream_sources.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. Each shape here
// is something a stream holds that it did not hold before it could wait or
// keep a reason, and a count that goes wrong on any of them is one leak per
// turn:
//
//   a pull in flight, which is the stream held by the continuation parked on
//     the promise and the promise held by the stream.
//   reads waiting behind one another, each a promise the stream holds until
//     it is answered, and a cancel that arrives with a pull still out.
//   a reason, which is a counted value handed to every read, to `closed`, to a
//     pipe and the sink it aborts, and to both branches of a tee.
//   a body read off a stream, which holds the message until the stream ends.
//   a branch of a tee whose reader was let go with a read still waiting, which
//     is held by nothing but itself until that read is answered.

const TURNS = Number(process.argv[2] ?? "500");
const encoder = new TextEncoder();

class Gone extends Error {
  code: number;
  constructor(message: string, code: number) {
    super(message);
    this.name = "Gone";
    this.code = code;
  }
}

async function rejection(p: Promise<unknown>): Promise<unknown> {
  try {
    await p;
  } catch (e) {
    return e;
  }
  return "it resolved";
}

function tick(): Promise<void> {
  return Promise.resolve();
}

async function pulled(): Promise<number> {
  let n = 0;
  const s = new ReadableStream<Uint8Array<ArrayBuffer>>({
    async pull(c) {
      await tick();
      n++;
      if (n > 3) c.close();
      else c.enqueue(encoder.encode("chunk " + n));
    },
  });
  let bytes = 0;
  for await (const chunk of s) bytes += chunk.length;
  return bytes;
}

async function started(): Promise<number> {
  const s = new ReadableStream<string>({
    async start(c) {
      await tick();
      c.enqueue("started");
    },
    pull(c): void {
      c.close();
    },
  });
  let n = 0;
  for await (const chunk of s) n += chunk.length;
  return n;
}

async function queued(): Promise<number> {
  let n = 0;
  const s = new ReadableStream<string>({
    async pull(c) {
      await tick();
      n++;
      c.enqueue("q" + n);
    },
  });
  const r = s.getReader();
  const a = r.read();
  const b = r.read();
  const c = r.read();
  const x = await a;
  const y = await b;
  const z = await c;
  // A fourth pull is out by now, and what it enqueues after this is refused.
  await r.cancel();
  return (x.done ? 0 : 1) + (y.done ? 0 : 1) + (z.done ? 0 : 1);
}

async function failed(turn: number): Promise<number> {
  const boom = new Gone("gone " + turn, turn);
  const s = new ReadableStream<string>({
    start(c): void {
      c.enqueue("dropped");
      c.error(boom);
    },
  });
  const r = s.getReader();
  const a = await rejection(r.read());
  const b = await rejection(r.read());
  const c = await rejection(r.closed);
  return (a === boom ? 1 : 0) + (b === boom ? 1 : 0) + (c === boom ? 1 : 0);
}

async function failedLater(turn: number): Promise<number> {
  let n = 0;
  const s = new ReadableStream<string>({
    async pull(c) {
      await tick();
      n++;
      if (n === 2) throw new Gone("later " + turn, turn);
      c.enqueue("ok");
    },
  });
  const r = s.getReader();
  await r.read();
  const first = rejection(r.read());
  const second = rejection(r.read());
  const e = await first;
  await second;
  const thrower = new ReadableStream<string>({
    pull(): void {
      throw "thrown from a pull";
    },
  });
  const t = await rejection(thrower.getReader().read());
  return (e instanceof Gone ? 1 : 0) + (t === "thrown from a pull" ? 1 : 0);
}

async function bodies(): Promise<number> {
  let n = 0;
  const s = new ReadableStream<Uint8Array<ArrayBuffer>>({
    async pull(c) {
      await tick();
      n++;
      if (n > 2) c.close();
      else c.enqueue(encoder.encode("body " + n));
    },
  });
  const text = await new Response(s).text();
  let m = 0;
  const bad = new ReadableStream<Uint8Array<ArrayBuffer>>({
    pull(c): void {
      m++;
      if (m === 2) c.error("the body broke");
      else c.enqueue(encoder.encode("x"));
    },
  });
  const e = await rejection(new Response(bad).arrayBuffer());
  return text.length + (e === "the body broke" ? 1 : 0);
}

async function piped(turn: number): Promise<number> {
  const boom = new Gone("pipe " + turn, turn);
  const source = new ReadableStream<string>({
    start(c): void {
      c.enqueue("one");
      c.error(boom);
    },
  });
  const sink = new WritableStream<string>({ write(): void {}, abort(): void {} });
  const a = await rejection(source.pipeTo(sink));
  const feed = new ReadableStream<string>({
    start(c): void {
      c.error(boom);
    },
  });
  const upper = new TransformStream<string, string>({
    transform(chunk, c): void {
      c.enqueue(chunk.toUpperCase());
    },
  });
  const b = await rejection(feed.pipeThrough(upper).getReader().read());
  return (a === boom ? 1 : 0) + (b === boom ? 1 : 0);
}

async function teed(turn: number): Promise<number> {
  const source = new ReadableStream<string>({
    start(c): void {
      c.enqueue("t" + turn);
      c.close();
    },
  });
  const [l, r] = source.tee();
  // Each reader is let go on the line that asks, with its read still waiting.
  const a = await l.getReader().read();
  const b = await r.getReader().read();
  const broken = new ReadableStream<string>({
    start(c): void {
      c.error("the source broke");
    },
  });
  const [x, y] = broken.tee();
  const e = await rejection(x.getReader().read());
  const f = await rejection(y.getReader().read());
  return (a.value === b.value ? 1 : 0) + (e === f ? 1 : 0);
}

async function sinks(turn: number): Promise<number> {
  const boom = new Gone("sink " + turn, turn);
  const picky = new WritableStream<string>({
    write(chunk, c): void {
      if (chunk === "bad") c.error(boom);
    },
  });
  const w = picky.getWriter();
  await w.write("good");
  await w.write("bad");
  const a = await rejection(w.write("more"));
  const b = await rejection(w.closed);

  const strict = new TransformStream<string, string>({
    transform(chunk, c): void {
      if (chunk === "bad") c.error(boom);
      else c.enqueue(chunk);
    },
  });
  const reader = strict.readable.getReader();
  const writer = strict.writable.getWriter();
  const first = reader.read();
  await writer.write("fine");
  await first;
  const next = rejection(reader.read());
  await writer.write("bad");
  const c = await next;
  const d = await rejection(writer.write("after"));

  const cut = new TransformStream<string, string>({
    transform(chunk, ctl): void {
      ctl.enqueue(chunk);
      ctl.terminate();
    },
  });
  const out = cut.readable.getReader();
  const into = cut.writable.getWriter();
  const last = out.read();
  await into.write("last");
  await last;
  await out.read();
  const g = await rejection(into.write("more"));
  return (a === boom ? 1 : 0) + (b === boom ? 1 : 0) + (c === boom ? 1 : 0)
    + (d === boom ? 1 : 0) + (g instanceof Error ? 1 : 0);
}

let total = 0;
for (let turn = 0; turn < TURNS; turn++) {
  total += await pulled();
  total += await started();
  total += await queued();
  total += await failed(turn);
  total += await failedLater(turn);
  total += await bodies();
  total += await piped(turn);
  total += await teed(turn);
  total += await sinks(turn);
}

console.log(total / TURNS);

export {};
