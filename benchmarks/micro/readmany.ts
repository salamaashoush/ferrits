// Many small files, which is the other half: per-call overhead rather than
// throughput.
//
// Each read is a work item, a path copy, a promise, a descriptor and a
// completion, and at two kilobytes a file none of the time is the read itself.
// What this catches is a per-call allocation that looked free against eight
// megabytes.
//
// Awaited one at a time rather than through `Promise.all`, because the point is
// the cost of a call and not the width of the pool.
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { readFile } from "node:fs/promises";

const dir = "/tmp/ferrits-readmany-bench";

if (!existsSync(dir + "/f199.txt")) {
  mkdirSync(dir);
  let block = "";
  for (let i = 0; i < 60; i++) block += "the quick brown fox jumps over it\n";
  for (let i = 0; i < 200; i++) writeFileSync(dir + "/f" + i + ".txt", block);
}

const start = Date.now();
let total = 0;
for (let round = 0; round < 10; round++) {
  for (let i = 0; i < 200; i++) {
    total += (await readFile(dir + "/f" + i + ".txt", "utf8")).length;
  }
}
console.log("readmany:" + (Date.now() - start));
console.log("check:" + total);
