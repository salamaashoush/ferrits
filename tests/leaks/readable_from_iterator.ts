// `Readable.from` over a generator and over an async generator, at two sizes.
//
//   ./target/release/ferrits build --stats tests/leaks/readable_from_iterator.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. A stream over an
// iterator holds the iterator, every chunk it read ahead of whoever is
// reading, the promise a `for await` is parked on, and the error it failed
// with, and each way of ending one gives a different subset of those back:
// read to the end, left by a `break` with a chunk still queued, destroyed from
// inside a listener, failed by the generator, or never read at all.
//
// The cycle is the one every emitter here has. A listener that captured the
// stream it is on is held by that stream, so the listeners go at `close`
// rather than when a count falls that never will.
import { Readable } from "node:stream";

const TURNS = Number(process.argv[2] ?? "200");

function* words(): Generator<string> {
  yield "one";
  yield "two";
  yield "three";
}

async function* bytes(): AsyncGenerator<Buffer> {
  yield Buffer.alloc(16);
  yield Buffer.alloc(32);
  yield Buffer.alloc(64);
}

function* failing(): Generator<string> {
  yield "one";
  throw new Error("the source failed");
}

async function* failingLater(): AsyncGenerator<Buffer> {
  yield Buffer.alloc(8);
  throw new Error("the source failed");
}

class Shelf {
  *[Symbol.iterator](): Generator<string> {
    yield "left";
    yield "right";
  }
}

async function walked(): Promise<number> {
  let n = 0;
  for await (const s of Readable.from(words())) n += s.length;
  for await (const b of Readable.from(bytes())) n += b.length;
  for await (const s of Readable.from(new Shelf())) n += s.length;
  return n;
}

// Left with the generator part way through and, over the async one, with a
// chunk read ahead that nobody will take.
async function left(): Promise<number> {
  let n = 0;
  for await (const s of Readable.from(words())) {
    n += s.length;
    break;
  }
  for await (const b of Readable.from(bytes())) {
    n += b.length;
    break;
  }
  return n;
}

function listened(): Promise<number> {
  return new Promise<number>((resolve) => {
    let n = 0;
    const r = Readable.from(bytes());
    r.on("data", (c) => {
      n += c.length;
    });
    r.on("close", () => resolve(n));
  });
}

// Destroyed by the listener the stream is holding, with a chunk still queued.
function stopped(): Promise<number> {
  return new Promise<number>((resolve) => {
    let n = 0;
    const r = Readable.from(words());
    r.on("data", (s) => {
      n += s.length;
      r.destroy();
    });
    r.on("close", () => resolve(n));
  });
}

async function failed(): Promise<number> {
  let n = 0;
  try {
    for await (const s of Readable.from(failing())) n += s.length;
  } catch (e) {
    n += (e as Error).message.length;
  }
  try {
    for await (const b of Readable.from(failingLater())) n += b.length;
  } catch (e) {
    n += (e as Error).message.length;
  }
  return n;
}

// The same failure heard by a listener, and one handed to `destroy`.
function reported(): Promise<number> {
  return new Promise<number>((resolve) => {
    let n = 0;
    const r = Readable.from(failing());
    r.on("data", (s) => {
      n += s.length;
    });
    r.on("error", (e) => {
      n += e.message.length;
    });
    r.on("close", () => resolve(n));
  });
}

function refused(): Promise<number> {
  return new Promise<number>((resolve) => {
    let n = 0;
    const r = Readable.from(words());
    r.on("error", (e) => {
      n += e.message.length;
    });
    r.on("close", () => resolve(n));
    r.destroy(new Error("not wanted"));
  });
}

async function viaWeb(): Promise<number> {
  const reader = Readable.toWeb(Readable.from(bytes())).getReader();
  let n = 0;
  for (;;) {
    const step = await reader.read();
    if (step.done || step.value === undefined) break;
    n += step.value.length;
  }
  return n;
}

async function main(): Promise<void> {
  let seen = 0;
  for (let i = 0; i < TURNS; i++) {
    seen += await walked();
    seen += await left();
    seen += await listened();
    seen += await stopped();
    seen += await failed();
    seen += await reported();
    seen += await refused();
    seen += await viaWeb();
    // Never read at all, so the generator is never started.
    const dropped = Readable.from(words());
    seen += dropped === null ? 1 : 0;
    // A web stream taken and let go without a read.
    const web = Readable.toWeb(Readable.from(bytes()));
    seen += web === null ? 1 : 0;
  }
  console.log("seen:", seen > 0);
}

await main();
