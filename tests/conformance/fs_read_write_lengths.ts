// A length left off a positioned read or write is the rest of the buffer, so
// the block-at-a-time hash loop reads the file rather than nothing. The range
// checks follow node's order and words, which differ between the two.
import { closeSync, mkdtempSync, openSync, readSync, rmSync, statSync, writeSync } from "node:fs";
import { open } from "node:fs/promises";
import { createHash } from "node:crypto";
import { tmpdir } from "node:os";
import { join } from "node:path";

const base = mkdtempSync(join(tmpdir(), "ferrits-fs-len-"));
const file = join(base, "data.bin");

const out = openSync(file, "w");
const body = new Uint8Array(3000);
for (let i = 0; i < body.length; i++) body[i] = (i * 7) & 0xff;
console.log(writeSync(out, body), writeSync(out, body, 2990), writeSync(out, body, 10, 5));
closeSync(out);
console.log(statSync(file).size);

function hashFile(path: string): string {
  const hash = createHash("sha512");
  const fd = openSync(path, "r");
  const block = new Uint8Array(1024);
  try {
    for (let n; (n = readSync(fd, block)) > 0;) hash.update(block.subarray(0, n));
  } finally {
    closeSync(fd);
  }
  return hash.digest("base64");
}
console.log(hashFile(file));

const b = new Uint8Array(64);
const fd = openSync(file, "r");
const w = openSync(join(base, "out.bin"), "w");
const cases: [number, number][] = [
  [70, 1], [-1, 1], [10, 60], [0, -1], [64, 1], [1.5, 1], [NaN, 1], [0, NaN], [0, 1.5], [70, 0], [0, 3e9], [1e21, 1], [0, 5],
];
function report(f: () => number): void {
  try {
    console.log(f());
  } catch (e) {
    const x = e as NodeJS.ErrnoException;
    console.log(x.name, x.code, x.message);
  }
}
for (const [o, l] of cases) {
  report(() => readSync(fd, b, o, l, 0));
  report(() => writeSync(w, b, o, l, 0));
}
closeSync(fd);
closeSync(w);

const r = await open(file, "r");
const h = await open(join(base, "out2.bin"), "w");
for (const [o, l] of cases) {
  try {
    console.log((await r.read(b, o, l, 0)).bytesRead, (await h.write(b, o, l, 0)).bytesWritten);
  } catch (e) {
    const x = e as NodeJS.ErrnoException;
    console.log(x.name, x.code, x.message);
  }
}
console.log((await r.read(b)).bytesRead, (await h.write(b)).bytesWritten);
await r.close();
await h.close();
rmSync(base, { recursive: true, force: true });
