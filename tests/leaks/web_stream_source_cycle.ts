// A web stream whose source or sink captured its own controller, which is the
// stream: `start(c) { controller = c }` is a cycle through the runtime's
// stream object. Read to the end, cancelled, failed, closed, and let go of
// before anything was read, on both sides.
//
// `live=` on the last line has to be the same at both sizes.
const TURNS = Number(process.argv[2] ?? "200");

function source(n: number): ReadableStream<Uint8Array> {
  let controller: ReadableStreamDefaultController<Uint8Array> | undefined;
  let sent = 0;
  return new ReadableStream<Uint8Array>({
    start(c: ReadableStreamDefaultController<Uint8Array>): void {
      controller = c;
    },
    pull(): void {
      if (sent === n) controller!.close();
      else controller!.enqueue(new Uint8Array(++sent));
    },
    cancel(): void {
      controller = undefined;
    },
  });
}

function sink(log: number[]): WritableStream<Uint8Array> {
  let controller: WritableStreamDefaultController | undefined;
  return new WritableStream<Uint8Array>({
    start(c: WritableStreamDefaultController): void {
      controller = c;
    },
    write(chunk: Uint8Array): void {
      log.push(chunk.length);
      if (chunk.length > 2) controller!.error(new Error("too long"));
    },
  });
}

async function read(s: ReadableStream<Uint8Array>): Promise<number> {
  const reader = s.getReader();
  let n = 0;
  for (;;) {
    const step = await reader.read();
    if (step.done || step.value === undefined) break;
    n += step.value.length;
  }
  return n;
}

async function turn(): Promise<number> {
  let n = await read(source(3));
  const cancelled = source(5).getReader();
  n += (await cancelled.read()).value?.length ?? 0;
  await cancelled.cancel();
  const log: number[] = [];
  const writer = sink(log).getWriter();
  await writer.write(new Uint8Array(1));
  await writer.write(new Uint8Array(3));
  try {
    await writer.write(new Uint8Array(1));
  } catch (e) {
    n += (e as Error).message.length;
  }
  const closing = sink(log).getWriter();
  await closing.write(new Uint8Array(2));
  await closing.close();
  // Never read and never written.
  const dropped = source(2);
  const unused = sink(log);
  n += dropped === null || unused === null ? 1 : 0;
  return n + log.length;
}

let seen = 0;
for (let i = 0; i < TURNS; i++) seen += await turn();
console.log("seen:", seen > 0);
