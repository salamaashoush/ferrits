// The metadata half of `node:fs`, which is what a build tool and a module
// resolver spend their syscalls on: `existsSync` and `statSync` per candidate
// path, over and over.
//
// `readfile.ts` covers reading bytes; this is the calls whose answer is a
// number or a boolean, where the syscall is the same everywhere and what
// differs is what each engine wraps around it. Node builds a `Stats` object
// with fourteen accessors per call; here the fields are read straight out of
// the struct the syscall filled.
import { closeSync, existsSync, fstatSync, openSync, readdirSync, statSync } from "node:fs";

const SELF = "benchmarks/micro/nodefs.ts";
const DIR = "benchmarks/micro";
const MISSING = "benchmarks/micro/not-here.ts";
const N = 20000;
let sink = 0;

for (let i = 0; i < 500; i++) sink += existsSync(SELF) ? 1 : 0;
sink = 0;

const start = Date.now();
for (let i = 0; i < N; i++) {
  sink += existsSync(SELF) ? 1 : 0;
  sink += existsSync(MISSING) ? 0 : 2;
  const st = statSync(SELF);
  sink += st.isFile() ? 4 : 0;
  sink += st.isDirectory() ? 0 : 8;
  sink += st.size > 0 ? 16 : 0;
  sink += st.mode & 1;
  const fd = openSync(SELF, "r");
  sink += fstatSync(fd).size > 0 ? 32 : 0;
  closeSync(fd);
  if (i % 100 === 0) sink += readdirSync(DIR).length;
}
console.log("nodefs:" + (Date.now() - start));
console.log("check:" + sink);
