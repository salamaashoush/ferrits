// The same large file as `readfile.ts`, read as bytes rather than as text.
//
// `readfile.ts` measures how many times the bytes are moved on the way into a
// string. This measures the case where nothing asks for a string at all, which
// is what node answers a `Buffer` for and what anything that is not text does:
// an image, an archive, a model, a compiled artifact.
//
// It is the cheaper of the two here and by a wide margin, and the reason is
// what is *not* done. A string read has to measure the UTF-16 length and
// replace whatever is not valid UTF-8, which is a second pass over the whole
// buffer; a byte read has neither to do, and it reads straight into the array's
// own payload rather than through a staging block, so nothing is copied either.
// Node reads into a Buffer too, so this is the honest comparison of the two
// runtimes doing the same work.
//
// The file is built on the first run and left in place, so the number is the
// read rather than the write.
import { existsSync, writeFileSync, readFileSync } from "node:fs";

const path = "/tmp/ferrits-readfile-bench.txt";

if (!existsSync(path)) {
  let block = "";
  for (let i = 0; i < 512; i++) block += "the quick brown fox jumps over it\n";
  let all = "";
  // 512 * 34 bytes a block, 480 blocks: a little over 8 MB.
  for (let i = 0; i < 480; i++) all += block;
  writeFileSync(path, all);
}

// A hundred, for the reason `readfile.ts` gives: a short burst measures the
// core it was scheduled on rather than the work.
const N = 100;
const start = Date.now();
let total = 0;
for (let i = 0; i < N; i++) total += readFileSync(path).length;
console.log("readbytes:" + (Date.now() - start));
console.log("check:" + total);
