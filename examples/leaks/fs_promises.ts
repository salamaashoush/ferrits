// A file read handed to the threadpool every turn, resolved and dropped.
//
//   ./target/release/tsllvm build --stats examples/leaks/fs_promises.ts -o /tmp/t
//   /tmp/t 1000 && /tmp/t 2000
//
// `live=` on the last line has to be the same at both sizes. Each turn makes a
// promise, a work item, a copy of the path, a copy of the bytes and a string,
// and the ones that are not counted are freed by hand in the completion. A
// rejection takes the other path, where the Error and its message are counted
// and the promise owns them until the catch does.
import { writeFileSync, unlinkSync } from "node:fs";
import { readFile as read } from "node:fs/promises";

const path = "./fs-leaks.tmp";
writeFileSync(path, "some bytes to read back\n");

let n = 0;
const N = Number(process.argv[2] ?? "1000");
for (let i = 0; i < N; i++) {
  n += (await read(path, "utf8")).length;
  try {
    await read("./not-here.tmp", "utf8");
  } catch (e) {
    n += e instanceof Error ? 1 : 0;
  }
}
unlinkSync(path);
console.log(n);
