// A file read and written as a stream, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/file_streams.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. A `Readable` owns
// three things a walk could lose: the web stream underneath it, the file
// source that stream holds, and the descriptor that source opened. None of
// them is given back at a terminal state the way a socket's are, because
// nothing outside holds a `Readable`: its count reaching zero is the only
// point there is, and a read still on a pool thread is what has to hold it
// until then.
//
// The four shapes are the four a program writes: read to the end with
// listeners, read to the end with `for await`, stop early with `destroy`, and
// let one go without reading it at all. The writable half is here too, and its
// own thing to lose is the reference it takes on itself: nothing outside keeps
// a stream alive while its bytes are still going out, so the sink does, and a
// stream destroyed with bytes still queued is holding itself up for a write
// that will never happen.
import {
  createReadStream,
  createWriteStream,
  mkdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";

const TURNS = Number(process.argv[2] ?? "200");

const root = "./file-stream-leaks.tmp";
rmSync(root, { recursive: true, force: true });
mkdirSync(root);
const path = root + "/bytes.bin";
// Larger than one chunk, so every walk takes more than one turn.
writeFileSync(path, Buffer.alloc(200000));

async function main(): Promise<void> {
  let seen = 0;
  for (let i = 0; i < TURNS; i++) {
    seen += await counted();
    seen += await walked();
    seen += await stopped();
    // Never read. The stream goes when the last reference to it does, and the
    // descriptor with it.
    const dropped = createReadStream(path);
    seen += dropped === null ? 1 : 0;

    seen += await copied();
    seen += await abandoned();
  }
  console.log("seen:", seen > 0);
}

function counted(): Promise<number> {
  return new Promise<number>((resolve) => {
    const rs = createReadStream(path);
    let n = 0;
    rs.on("data", (c) => {
      n += c.length;
    });
    rs.on("close", () => resolve(n));
  });
}

async function walked(): Promise<number> {
  const rs = createReadStream(path);
  let n = 0;
  for await (const chunk of rs) n += chunk.length;
  return n;
}

function stopped(): Promise<number> {
  return new Promise<number>((resolve) => {
    const rs = createReadStream(path);
    let n = 0;
    rs.on("data", (c) => {
      n += c.length;
      if (n >= 65536) rs.destroy();
    });
    rs.on("close", () => resolve(n));
  });
}

// A pipe, which is the two halves against each other: the reads are paced by
// what the writes have taken.
function copied(): Promise<number> {
  return new Promise<number>((resolve) => {
    const rs = createReadStream(path);
    const ws = createWriteStream(root + "/copy.bin");
    ws.on("finish", () => resolve(1));
    rs.pipe(ws);
  });
}

// Written to and then destroyed with the bytes still queued.
function abandoned(): Promise<number> {
  return new Promise<number>((resolve) => {
    const ws = createWriteStream(root + "/abandoned.bin");
    ws.write(Buffer.alloc(1024));
    ws.on("close", () => resolve(1));
    ws.destroy();
  });
}

await main();
rmSync(root, { recursive: true, force: true });
