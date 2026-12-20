// bun-diverges: bun words a closed handle as the syscall does, "Bad file
// descriptor", where node has two words of its own, and it answers a
// `SystemError` where node answers the `RangeError` its `fd` check raises.
// Node is the reference the contract names and every other line here agrees.
//
// `FileHandle`'s two streams, and the ownership rule they settle.
//
// The descriptor is **taken** rather than lent, which is node's own answer
// rather than a choice here: `fh.fd` is -1 afterwards, every later operation
// on the handle is node's "file closed", a second stream over it is a
// `RangeError` naming the -1, and `fh.close()` resolves having nothing left to
// close. A `dup(2)` would have left the handle usable and diverged from all
// four.
//
// The other half of the rule is where a stream starts: at the descriptor's own
// offset, so a read or a write through the handle before one is what decides
// what the stream sees.
import { open } from "node:fs/promises";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = mkdtempSync(join(tmpdir(), "ferrits-handle-streams-"));
const src = join(base, "src.bin");
writeFileSync(src, Buffer.alloc(200000, 3));

// The chunk boundaries are the file's own: 65536 at a time, which is what
// `fs.createReadStream` reads and what a `data` listener sees.
const fh = await open(src, "r");
const sizes: number[] = [];
const rs = fh.createReadStream();
rs.on("data", (c) => {
  sizes.push(c.length);
});
await new Promise<void>((done) => {
  rs.on("end", () => done());
});
console.log("chunks:", sizes.join(","));
console.log("fd after:", fh.fd);
try {
  await fh.read(Buffer.alloc(4), 0, 4, 0);
  console.log("read after: no error");
} catch (e) {
  console.log("read after:", (e as Error).message);
}
try {
  fh.createReadStream();
  console.log("second: no error");
} catch (e) {
  console.log("second:", (e as Error).name + ": " + (e as Error).message);
}
await fh.close();
console.log("close after: resolved");

// Where the handle is, is where the stream starts.
const numbers = join(base, "numbers.txt");
writeFileSync(numbers, "0123456789");
const reading = await open(numbers, "r");
await reading.read(Buffer.alloc(4), 0, 4);
let tail = "";
const rest = reading.createReadStream();
rest.on("data", (c) => {
  tail += c.toString();
});
await new Promise<void>((done) => {
  rest.on("end", () => done());
});
console.log("from offset:", tail);

// The same from the other end. `write` moves the descriptor and the stream
// carries on from there rather than truncating.
const target = join(base, "target.txt");
writeFileSync(target, "XXXXXXXXXX");
const writing = await open(target, "r+");
await writing.write(Buffer.from("ab"));
const ws = writing.createWriteStream();
ws.write(Buffer.from("YZ"));
ws.end();
await new Promise<void>((done) => {
  ws.on("finish", () => done());
});
console.log("wrote:", readFileSync(target, "utf8"));
console.log("write fd after:", writing.fd);
await writing.close();

rmSync(base, { recursive: true, force: true });
