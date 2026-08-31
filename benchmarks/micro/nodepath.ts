// `node:path`, which is what a build tool spends its time in.
//
// Every one of these is a scan for `/` and a slice, so the whole benchmark is
// short-string work with no allocation that outlives the call. That is the
// shape this compiler should be best at: node's answer goes through a JS
// implementation over UTF-16 code units with a per-call argument check, and
// this one is a byte scan the optimiser can see through.
import { basename, dirname, extname, isAbsolute, join, normalize, relative, resolve } from "node:path";

const PATHS: string[] = [
  "/usr/local/lib/node_modules/typescript/lib/tsc.js",
  "src/build/lower/path.rs",
  "./a/../b/./c/d.txt",
  "/tmp/x/y/../../z",
  "package.json",
  "/a/b/c/d/e/f/g/h/i/j/k.min.js.map",
];
const N = 120000;
let sink = 0;

for (let i = 0; i < 2000; i++) sink += basename(PATHS[0]!).length;
sink = 0;

const start = Date.now();
for (let i = 0; i < N; i++) {
  const p = PATHS[i % 6]!;
  sink += basename(p).length;
  sink += dirname(p).length;
  sink += extname(p).length;
  sink += normalize(p).length;
  sink += isAbsolute(p) ? 1 : 0;
  sink += join(p, "..", "out.js").length;
  sink += join("/root", p).length;
  sink += resolve("/base", p).length;
  sink += relative("/usr/local/lib", "/usr/share/doc").length;
  sink += basename(p, ".js").length;
}
console.log("nodepath:" + (Date.now() - start));
console.log("check:" + sink);
