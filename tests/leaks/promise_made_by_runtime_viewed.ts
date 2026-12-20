// A file's bytes awaited through a `Promise<unknown>`, every turn.
//
//   ./target/release/ferrits --stats tests/leaks/promise_made_by_runtime_viewed.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// The promise is the runtime's, made with the one table it has for every
// array. A read through another promise type asks the promise which type it
// holds, and one that could not answer handed the bytes on as an `unknown`
// that held nothing, so nothing let go of them.
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";

const N = Number(process.argv[2] ?? "500");
const file = "./promise-made-by-runtime-viewed-leaks.txt";
fs.writeFileSync(file, "twelve bytes");

const reader: (path: string) => Promise<unknown> = fsp.readFile;
let seen = 0;
for (let i = 0; i < N; i++) {
  const direct: Promise<unknown> = fsp.readFile(file);
  seen += (await direct) instanceof Uint8Array ? 1 : 0;
  seen += typeof (await reader(file)) === "object" ? 1 : 0;
}
fs.rmSync(file);
console.log("seen " + seen);
