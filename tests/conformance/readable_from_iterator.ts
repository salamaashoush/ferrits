// `Readable.from` over a generator, an async generator and a class that is
// iterable, which is node's shape over something that is not in memory yet.
//
// What is pinned is when the generator runs. Its body is the program's own
// code, so a step taken early or late is a line printed in a different place,
// and node's answer is not one rule: a `for await` over an async generator
// finds it a step ahead, one over a sync generator finds it exactly level, and
// a `data` listener finds a sync generator a step ahead and an async one
// level. A turn of the loop between two chunks moves the sync case ahead too.
// Each line below is one of those, written out as the order things happened.
//
// The rest is how one ends: the generator's own `finally` on a `break` and on
// `destroy`, what it threw reaching the loop and the `error` listener as the
// same object, and the chunk read ahead of a `destroy` still being handed
// over, which is node's order and not an oversight.
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { createWriteStream, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const log: string[] = [];
function show(what: string): void {
  console.log(what + ": " + log.join(" | "));
  log.length = 0;
}

// A turn of the loop, which is what lets the tick queue run.
function turn(): Promise<void> {
  return new Promise<void>((resolve) => setImmediate(resolve));
}

function* letters(): Generator<string> {
  try {
    log.push("gen a");
    yield "a";
    log.push("gen b");
    yield "b";
    log.push("gen c");
    yield "c";
    log.push("gen end");
  } finally {
    log.push("gen finally");
  }
}

async function* slowLetters(): AsyncGenerator<string> {
  log.push("agen a");
  yield "a";
  log.push("agen b");
  yield "b";
  log.push("agen c");
  yield "c";
  log.push("agen end");
}

// Making one starts nothing.
{
  const r = Readable.from(letters());
  await turn();
  log.push("not started");
  await new Promise<void>((resolve) => {
    r.on("close", () => {
      log.push("close");
      resolve();
    });
    r.destroy();
  });
  show("never read");
}

// The four orders.
for await (const c of Readable.from(slowLetters())) {
  log.push("got " + c);
  await Promise.resolve();
  log.push("after " + c);
}
show("for await, async generator");

for await (const c of Readable.from(letters())) {
  log.push("got " + c);
  await Promise.resolve();
  log.push("after " + c);
}
show("for await, generator");

{
  const r = Readable.from(letters());
  r.on("data", (c) => log.push("data " + c));
  r.on("end", () => log.push("end"));
  await new Promise<void>((resolve) => {
    r.on("close", () => {
      log.push("close");
      resolve();
    });
    log.push("listening");
  });
  show("data, generator");
}

{
  const r = Readable.from(slowLetters());
  r.on("data", (c) => log.push("data " + c));
  r.on("end", () => log.push("end"));
  await new Promise<void>((resolve) => {
    r.on("close", () => {
      log.push("close");
      resolve();
    });
    log.push("listening");
  });
  show("data, async generator");
}

// A turn of the loop between two chunks is where node reads ahead.
for await (const c of Readable.from(letters())) {
  log.push("got " + c);
  await turn();
  log.push("turned " + c);
}
show("a turn between, generator");

for await (const c of Readable.from(slowLetters())) {
  log.push("got " + c);
  await turn();
  log.push("turned " + c);
}
show("a turn between, async generator");

// Leaving early is `return()` on the generator, before the next statement.
for await (const c of Readable.from(letters())) {
  log.push("got " + c);
  if (c === "a") break;
}
log.push("after the loop");
show("break");

async function first(): Promise<string> {
  for await (const c of Readable.from(letters())) return c;
  return "nothing";
}
log.push(await first());
show("return");

// Destroyed from inside a listener: the generator is closed where `destroy`
// is called, and the chunk already read ahead is still handed over.
{
  const r = Readable.from(letters());
  r.on("data", (c) => {
    log.push("data " + c);
    if (c === "a") {
      r.destroy();
      log.push("destroyed");
    }
  });
  r.on("end", () => log.push("end"));
  await new Promise<void>((resolve) => {
    r.on("close", () => {
      log.push("close");
      resolve();
    });
  });
  show("destroy in a listener");
}

// Paused by name and resumed a turn later.
{
  const r = Readable.from(letters());
  r.on("data", (c) => {
    log.push("data " + c);
    if (c === "a") {
      r.pause();
      log.push("paused");
      setImmediate(() => {
        log.push("resuming");
        r.resume();
      });
    }
  });
  r.on("end", () => log.push("end"));
  await new Promise<void>((resolve) => {
    r.on("close", () => {
      log.push("close");
      resolve();
    });
  });
  show("pause and resume");
}

// A generator that throws fails the stream with what it threw.
const boom = new Error("the generator threw");
function* failing(): Generator<string> {
  log.push("gen a");
  yield "a";
  log.push("gen throws");
  throw boom;
}
async function* failingLater(): AsyncGenerator<string> {
  log.push("agen a");
  yield "a";
  log.push("agen throws");
  throw boom;
}

try {
  for await (const c of Readable.from(failing())) log.push("got " + c);
} catch (e) {
  log.push("caught " + (e as Error).message + " " + (e === boom));
}
show("throw, generator");

try {
  for await (const c of Readable.from(failingLater())) log.push("got " + c);
} catch (e) {
  log.push("caught " + (e as Error).message + " " + (e === boom));
}
show("throw, async generator");

{
  const r = Readable.from(failing());
  r.on("data", (c) => log.push("data " + c));
  r.on("end", () => log.push("end"));
  r.on("error", (e) => log.push("error " + e.message + " " + (e === boom)));
  await new Promise<void>((resolve) => {
    r.on("close", () => {
      log.push("close");
      resolve();
    });
  });
  show("throw, listeners");
}

{
  const r = Readable.from(failingLater());
  r.on("data", (c) => log.push("data " + c));
  r.on("end", () => log.push("end"));
  r.on("error", (e) => log.push("error " + e.message + " " + (e === boom)));
  await new Promise<void>((resolve) => {
    r.on("close", () => {
      log.push("close");
      resolve();
    });
  });
  show("throw, listeners, async generator");
}

// A generator that stops part way until it is let go on.
let release: () => void = () => {};
let held: Promise<void> = Promise.resolve();
function hold(): void {
  held = new Promise<void>((resolve) => {
    release = resolve;
  });
}
async function* stalled(): AsyncGenerator<string> {
  yield "a";
  await held;
  yield "b";
}

// `destroy(error)` while a loop is waiting for the next chunk, which is a step
// of the generator in flight. Nothing of the close is seen until that step has
// settled: node queues the generator's `return()` behind it. Then `error`,
// `close` and the loop's rejection, each with the error that was handed in.
{
  hold();
  const stop = new Error("stopped");
  const r = Readable.from(stalled());
  r.on("error", (e) => log.push("error " + e.message + " " + (e === stop)));
  r.on("close", () => log.push("close"));
  const reading = (async () => {
    try {
      for await (const c of r) log.push("got " + c);
    } catch (e) {
      log.push("caught " + (e as Error).message + " " + (e === stop));
    }
  })();
  await turn();
  log.push("destroying");
  r.destroy(stop);
  log.push("destroy returned");
  await turn();
  log.push("still waiting");
  release();
  await reading;
  await turn();
  show("destroy with an error");
}

// A plain `destroy()` under a loop that is waiting is a premature close.
{
  hold();
  const r = Readable.from(stalled());
  const reading = (async () => {
    try {
      for await (const c of r) log.push("got " + c);
    } catch (e) {
      log.push("caught " + (e as Error).message);
    }
  })();
  await turn();
  r.destroy();
  await turn();
  log.push("still waiting");
  release();
  await reading;
  await turn();
  show("destroy under a loop");
}

// What is read need not be a generator: a class is read through the iterator
// it declares, the async one where it has both.
class Ticks {
  n: number;
  constructor(n: number) {
    this.n = n;
  }
  async *[Symbol.asyncIterator](): AsyncGenerator<string> {
    for (let i = 0; i < this.n; i++) yield "tick" + i;
  }
}
class Shelf {
  *[Symbol.iterator](): Generator<string> {
    yield "left";
    yield "right";
  }
}
class Both {
  *[Symbol.iterator](): Generator<string> {
    yield "sync";
  }
  async *[Symbol.asyncIterator](): AsyncGenerator<string> {
    yield "async";
  }
}
for await (const t of Readable.from(new Ticks(3))) log.push(t);
for await (const s of Readable.from(new Shelf())) log.push(s);
for await (const s of Readable.from(new Both())) log.push(s);
show("classes");

// A string is one chunk however long it is, from a generator as from an
// array, and a stream of bytes keeps the chunks it was given.
function* phrases(): Generator<string> {
  yield "one two";
  yield "";
  yield "three";
}
for await (const s of Readable.from(phrases())) log.push("[" + s + "]");
for await (const s of Readable.from(["four five", "six"])) log.push("[" + s + "]");
show("strings");

async function* bytes(): AsyncGenerator<Buffer> {
  yield Buffer.from("one ");
  yield Buffer.from("two ");
  yield Buffer.from("three");
}
function* moreBytes(): Generator<Buffer> {
  yield Buffer.from("alpha ");
  yield Buffer.from("beta");
}
for await (const b of Readable.from(bytes())) log.push(String(b.length));
for await (const b of Readable.from(moreBytes())) log.push(b.toString("utf8"));
show("bytes");

function* nothing(): Generator<string> {}
for await (const s of Readable.from(nothing())) log.push(s);
log.push("done");
show("empty");

// The same stream behind the other consumers: a pipe, both `pipeline`s'
// promise form, and the web stream node's adapter makes by listening.
const base = mkdtempSync(join(tmpdir(), "ferrits-from-"));

await new Promise<void>((resolve) => {
  const out = Readable.from(bytes()).pipe(createWriteStream(join(base, "a.txt")));
  out.on("finish", () => {
    log.push("finish");
    resolve();
  });
});
log.push(readFileSync(join(base, "a.txt"), "utf8"));
show("pipe");

await pipeline(Readable.from(moreBytes()), createWriteStream(join(base, "b.txt")));
log.push(readFileSync(join(base, "b.txt"), "utf8"));
show("pipeline");

async function* cutShort(): AsyncGenerator<Buffer> {
  yield Buffer.from("partial");
  throw boom;
}
try {
  await pipeline(Readable.from(cutShort()), createWriteStream(join(base, "c.txt")));
  log.push("no error");
} catch (e) {
  log.push("rejected " + (e as Error).message + " " + (e === boom));
}
show("pipeline, a source that throws");

{
  const reader = Readable.toWeb(Readable.from(bytes())).getReader();
  for (;;) {
    const step = await reader.read();
    if (step.done || step.value === undefined) break;
    log.push("web " + step.value.length);
  }
  show("toWeb");
}

rmSync(base, { recursive: true, force: true });
