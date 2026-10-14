// A file read stream sized by its `highWaterMark`.
//
// The mark is how much one read asks for, so it is how long each chunk a
// reader is handed is: 65536 where none is written, which is node's, and
// whatever a program names otherwise. One that is not a whole number is
// node's `TypeError`.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "read-mark-"));
const file = path.join(dir, "data");
fs.writeFileSync(file, Buffer.alloc(200000, 7));
async function sizes(mark?: number): Promise<string> {
  const lengths: number[] = [];
  const stream = mark === undefined ? fs.createReadStream(file) : fs.createReadStream(file, { highWaterMark: mark });
  for await (const chunk of stream) lengths.push(chunk.length);
  return lengths.join(",");
}
console.log(await sizes());
console.log(await sizes(64 * 1024));
console.log(await sizes(100000));
console.log((await sizes(1000)).split(",").length);
try {
  fs.createReadStream(file, { highWaterMark: -1 });
} catch (error) {
  const e = error as Error & { code?: string };
  console.log(e.name, e.code, e.message);
}
fs.rmSync(dir, { recursive: true });
export {};
