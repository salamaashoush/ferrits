// A file write stream's mark, and what it is told after `end`.
//
// `write` answers whether the caller may go on without waiting, and what
// decides it is how much is waiting against the mark, which is 65536 for
// every stream since node 22. `drain` follows a `write` that said no, once
// nothing is left waiting. A `write` after `end` is not a quiet no: it
// destroys the stream, which is `error` and `close` with no `finish`.
import { createWriteStream, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const dir = mkdtempSync(join(tmpdir(), "write-mark-"));

function marked(): Promise<void> {
  return new Promise((resolve) => {
    const path = join(dir, "marked");
    const out = createWriteStream(path);
    const log: string[] = [];
    out.on("drain", () => {
      log.push("drain");
      out.end();
    });
    out.on("finish", () => log.push("finish"));
    out.on("close", () => {
      log.push("close");
      console.log("marked:", log.join(" | "), readFileSync(path).length);
      resolve();
    });
    log.push("write " + out.write(Buffer.alloc(40000)));
    log.push("write " + out.write(Buffer.alloc(25535)));
    log.push("write " + out.write(Buffer.alloc(1)));
    log.push("write " + out.write(Buffer.alloc(10)));
  });
}

function writtenAfterEnd(): Promise<void> {
  return new Promise((resolve) => {
    const out = createWriteStream(join(dir, "ended"));
    const log: string[] = [];
    out.on("error", (error: Error & { code?: string }) => log.push(`error ${error.code} ${error.message}`));
    out.on("finish", () => log.push("finish"));
    out.on("close", () => {
      log.push("close");
      console.log("written after end:", log.join(" | "));
      resolve();
    });
    out.end(Buffer.from("abc"));
    log.push("write " + out.write(Buffer.from("more")));
  });
}

await marked();
await writtenAfterEnd();
rmSync(dir, { recursive: true });
