// One large file, read whole, which is what a build tool loading a bundle or a
// server templating a page does.
//
// The shape this measures is copies. A `readFile` that answers a string has to
// get the bytes out of the page cache and into a string, and every design
// differs only in how many times they are moved on the way. Node reads into a
// Buffer and then asks V8 to make a string of it, which scans the bytes and
// copies them again. This runtime reads on a pool thread straight into the
// buffer the string will own, so the bytes are moved once and scanned once.
//
// The file is built on the first run and left in place, so the number is the
// read rather than the write.
import { existsSync, writeFileSync } from "node:fs";
import { readFile } from "node:fs/promises";

const path = "/tmp/ferrits-readfile-bench.txt";

if (!existsSync(path)) {
  let block = "";
  for (let i = 0; i < 512; i++) block += "the quick brown fox jumps over it\n";
  let all = "";
  // 512 * 34 bytes a block, 480 blocks: a little over 8 MB.
  for (let i = 0; i < 480; i++) all += block;
  writeFileSync(path, all);
}

// A hundred rather than a handful. macOS starts a briefly-busy process on an
// efficiency core and promotes it only once it stays busy, so twenty reads
// measure the promotion rather than the read: the same loop costs 2.20 ms a
// read at twenty and 0.77 at a hundred.
const N = 100;
const start = Date.now();
let total = 0;
for (let i = 0; i < N; i++) total += (await readFile(path, "utf8")).length;
console.log("readfile:" + (Date.now() - start));
console.log("check:" + total);
