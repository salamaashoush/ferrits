// `Readable.from` and the two `toWeb`, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/stream_statics.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. Each of these
// hands a reference somewhere the other half cannot see. `Readable.from` takes
// one on every element of the array it was given and the stream is what gives
// them back; `toWeb` hands out the stream node's shape has been holding, so
// two owners release one object and the last one out is whichever the program
// let go of second.
//
// The write half is the one with a reference of its own to lose. The sink
// holds its owner up while it has work, so a `Writable` whose web writer was
// closed and a `Writable` whose web writer was dropped without closing both
// have to end up at the same count.
import { Readable, Writable } from "node:stream";
import { createReadStream, createWriteStream, mkdirSync, rmSync, writeFileSync } from "node:fs";

const TURNS = Number(process.argv[2] ?? "200");

const root = "./stream-statics-leaks.tmp";
rmSync(root, { recursive: true, force: true });
mkdirSync(root);
const path = root + "/bytes.bin";
writeFileSync(path, Buffer.alloc(200000));

async function main(): Promise<void> {
  let seen = 0;
  for (let i = 0; i < TURNS; i++) {
    seen += await walked();
    seen += await listened();
    seen += await concise();
    // Never read at all. The elements go back when the stream does.
    const dropped = Readable.from([Buffer.alloc(64), Buffer.alloc(64)]);
    seen += dropped === null ? 1 : 0;

    seen += await viaWeb();
    seen += await wroteViaWeb();
    // A web writer taken and let go without a close, with the sink still
    // holding its owner up for bytes nobody asked to be finished.
    const half = Writable.toWeb(createWriteStream(root + "/half.bin")).getWriter();
    seen += half === null ? 1 : 0;
  }
  console.log("seen:", seen > 0);
}

// An arrow whose body is an expression, written where a `void` is wanted.
//
// TypeScript lets a value be returned from a function whose declared result is
// `void`, which is what makes `(done) => rs.on("data", done)` ordinary rather
// than a mistake, and the value it produces belongs to nobody: it is not
// returned anywhere a caller reads. It used to be returned anyway, which left
// a counted value with no owner at all and leaked the stream once a call.
function apply(run: () => void): void {
  run();
}

function concise(): Promise<number> {
  return new Promise<number>((resolve) => {
    let n = 0;
    const r = Readable.from(["one", "two"]);
    r.on("end", () => resolve(n));
    // No braces, so `on` answering the stream is what this arrow answers.
    apply(() =>
      r.on("data", (s) => {
        n += s.length;
      }),
    );
  });
}

async function walked(): Promise<number> {
  let n = 0;
  for await (const s of Readable.from(["one", "two", "three"])) n += s.length;
  return n;
}

function listened(): Promise<number> {
  return new Promise<number>((resolve) => {
    const r = Readable.from([Buffer.alloc(16), Buffer.alloc(32)]);
    let n = 0;
    r.on("data", (c) => {
      n += c.length;
    });
    r.on("close", () => resolve(n));
  });
}

// The stream handed back is the one the `Readable` was holding, so both are
// released and neither may free it twice.
async function viaWeb(): Promise<number> {
  const reader = Readable.toWeb(createReadStream(path)).getReader();
  let n = 0;
  for (;;) {
    const step = await reader.read();
    if (step.done || step.value === undefined) break;
    n += step.value.length;
  }
  return n;
}

async function wroteViaWeb(): Promise<number> {
  const writer = Writable.toWeb(createWriteStream(root + "/out.bin")).getWriter();
  await writer.write(Buffer.alloc(4096));
  await writer.close();
  return 1;
}

await main();
rmSync(root, { recursive: true, force: true });
