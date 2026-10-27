// A `WritableStream` sink whose callbacks answer promises: nothing is written
// before `start`'s has fulfilled, one write is in flight at a time and settles
// with its promise, `close()` waits for the write in flight and settles with
// the sink's own `close`, and a write that rejects fails the stream with its
// reason.
const log: string[] = [];
const ws = new WritableStream<Uint8Array>({
  async start() { log.push("start"); await null; log.push("started"); },
  async write(chunk) {
    log.push("write " + chunk.length);
    await new Promise((r) => setTimeout(r, 5));
    log.push("wrote " + chunk.length);
  },
  async close() { log.push("close"); await null; log.push("closed"); },
});
const w = ws.getWriter();
const a = w.write(new Uint8Array(1)).then(() => log.push("a done"));
const b = w.write(new Uint8Array(2)).then(() => log.push("b done"));
await w.close();
log.push("close resolved");
await a;
await b;
console.log(log.join(" | "));

const failing = new WritableStream<Uint8Array>({
  async write(chunk) {
    if (chunk.length > 1) throw new Error("too long");
  },
});
const f = failing.getWriter();
await f.write(new Uint8Array(1));
console.log("first ok");
try {
  await f.write(new Uint8Array(2));
} catch (e) {
  console.log("second", (e as Error).message);
}
try {
  await f.write(new Uint8Array(1));
} catch (e) {
  console.log("third", (e as Error).message);
}

export {};
