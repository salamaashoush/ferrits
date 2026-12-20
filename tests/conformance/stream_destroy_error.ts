// `destroy(error)` on node's own streams over a file: the stream has failed
// rather than been abandoned.
//
// A plain `destroy()` is a premature close. With an error the listeners hear
// `error` and then `close`, a `for await` over the stream rejects with that
// same object rather than ending, and both events arrive a turn of the loop
// after the call: node closes the descriptor first, so everything the turn
// queued runs ahead of them, an immediate included.
import { createReadStream, createWriteStream, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const log: string[] = [];
function show(what: string): void {
  console.log(what + ": " + log.join(" | "));
  log.length = 0;
}
const base = mkdtempSync(join(tmpdir(), "ferrits-destroy-"));
const file = join(base, "in.bin");
writeFileSync(file, Buffer.alloc(200000, 7));

await new Promise<void>((resolve) => {
  setImmediate(() => {
    const stop = new Error("stop reading");
    const rs = createReadStream(file);
    rs.on("data", (c) => log.push("data " + c.length));
    rs.on("end", () => log.push("end"));
    rs.on("error", (e) => log.push("error " + e.message + " " + (e === stop)));
    rs.on("close", () => {
      log.push("close");
      resolve();
    });
    rs.destroy(stop);
    log.push("after destroy");
    Promise.resolve().then(() => log.push("microtask"));
    process.nextTick(() => log.push("tick"));
    setImmediate(() => log.push("immediate"));
  });
});
show("read stream");

await new Promise<void>((resolve) => {
  setImmediate(() => {
    const stop = new Error("stop writing");
    const ws = createWriteStream(join(base, "out.bin"));
    ws.on("finish", () => log.push("finish"));
    ws.on("error", (e) => log.push("error " + e.message + " " + (e === stop)));
    ws.on("close", () => {
      log.push("close");
      resolve();
    });
    ws.destroy(stop);
    log.push("after destroy");
    Promise.resolve().then(() => log.push("microtask"));
    process.nextTick(() => log.push("tick"));
    setImmediate(() => log.push("immediate"));
  });
});
show("write stream");

// A second `destroy` is nothing, with an error or without one.
await new Promise<void>((resolve) => {
  setImmediate(() => {
    const first = new Error("the first reason");
    const rs = createReadStream(file);
    rs.on("error", (e) => log.push("error " + e.message));
    rs.on("close", () => {
      log.push("close");
      resolve();
    });
    rs.destroy(first);
    rs.destroy(new Error("a second reason"));
    rs.destroy();
  });
});
show("destroyed twice");

// Under a loop that is reading it, the error is what the loop ends with.
{
  const stop = new Error("stop the loop");
  const rs = createReadStream(file);
  let read = 0;
  try {
    for await (const c of rs) {
      read += c.length;
      rs.destroy(stop);
    }
    log.push("ran out");
  } catch (e) {
    log.push("caught " + (e as Error).message + " " + (e === stop));
  }
  log.push("read " + read);
  show("under a loop");
}

// The error handed to the destination of a pipe by the source's own listener,
// which is how a program takes the destination down with the source.
await new Promise<void>((resolve) => {
  const stop = new Error("the source gave up");
  const rs = createReadStream(file);
  const ws = createWriteStream(join(base, "piped.bin"));
  rs.on("error", (e) => {
    log.push("source error " + e.message);
    ws.destroy(e);
  });
  ws.on("error", (e) => log.push("destination error " + e.message + " " + (e === stop)));
  ws.on("close", () => {
    log.push("destination close");
    resolve();
  });
  rs.pipe(ws);
  rs.destroy(stop);
});
show("through a pipe");
log.push(String(readFileSync(file).length));
show("the source file");

rmSync(base, { recursive: true, force: true });
