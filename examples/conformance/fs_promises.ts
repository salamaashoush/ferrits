// `node:fs/promises`, and the threadpool underneath it.
//
// POSIX has no portable asynchronous file read, so a `readFile` that answers a
// promise means a blocking read on another thread and a way to get the answer
// back. That way is the poller's wake: the pool thread posts the completion to
// the loop that asked and wakes it, and the loop builds the string and settles
// the promise on its own thread.
//
// Nothing the pool thread touches is counted. The bump allocator is a single
// unlocked global, so a string built off the loop thread would be a race that
// `--rc-check` cannot see; the bytes cross as plain memory and become a string
// only once they are back.
//
// The file is written and removed here rather than committed, so the test
// carries its own input and leaves nothing behind.
import { writeFileSync, unlinkSync, existsSync } from "node:fs";
import { readFile } from "node:fs/promises";

const path = "./fs-promises-conformance.tmp";
writeFileSync(path, "one\ntwo\nthree\n");

const text = await readFile(path, "utf8");
console.log("length:", text.length);
console.log("lines:", text.trim().split("\n").length);
console.log("first:", text.split("\n")[0]);

// Several at once, which is the whole point of the pool.
const many = await Promise.all([
  readFile(path, "utf8"),
  readFile(path, "utf8"),
  readFile(path, "utf8"),
]);
let total = 0;
for (let i = 0; i < many.length; i++) total += (many[i] ?? "").length;
console.log("three reads:", total);

// A read that cannot succeed rejects rather than throwing out of the call, and
// the rejection is an ordinary Error, so `instanceof` and `.message` answer.
try {
  await readFile("./definitely-not-here.tmp", "utf8");
  console.log("unreachable");
} catch (e) {
  console.log("rejected:", e instanceof Error);
  console.log("message:", e instanceof Error ? e.message : "?");
}

unlinkSync(path);
console.log("cleaned up:", !existsSync(path));
