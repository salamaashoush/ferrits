// `fs`'s callback forms, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/fs_callbacks.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. Each of these is
// a reaction holding two counted things, the promise it awaits and the closure
// it calls, and the frame is what owns both; the failure path is the one worth
// measuring twice, because the `Error` it hands the callback is the program's
// own layout and the reaction is what lets it go.
import { mkdirSync, readFile, readdir, rmSync, stat, unlink, writeFile, writeFileSync } from "node:fs";

const TURNS = Number(process.argv[2] ?? "200");

const root = "./fs-callback-leaks.tmp";
rmSync(root, { recursive: true, force: true });
mkdirSync(root);
const path = root + "/bytes.bin";
writeFileSync(path, Buffer.alloc(4096));

function step(run: (done: () => void) => void): Promise<number> {
  return new Promise<number>((resolve) => run(() => resolve(1)));
}

async function main(): Promise<void> {
  let seen = 0;
  let bytes = 0;
  for (let i = 0; i < TURNS; i++) {
    seen += await step((done) =>
      readFile(path, (_e, data) => {
        bytes += data.length;
        done();
      }),
    );
    seen += await step((done) =>
      stat(path, (_e, st) => {
        bytes += st.size;
        done();
      }),
    );
    seen += await step((done) =>
      readdir(root, (_e, names) => {
        bytes += names.length;
        done();
      }),
    );
    seen += await step((done) =>
      writeFile(root + "/out.bin", "x", () => {
        done();
      }),
    );
    // The failure path, which is where the `Error` is built and handed over.
    seen += await step((done) =>
      unlink(root + "/no-such-file", (e) => {
        bytes += e === null ? 0 : e.message.length;
        done();
      }),
    );
    seen += await step((done) =>
      readFile(root + "/no-such-file", (e, data) => {
        bytes += e === null ? 0 : e.message.length;
        bytes += data ? data.length : 0;
        done();
      }),
    );
  }
  console.log("seen:", seen > 0 && bytes > 0);
}

await main();
rmSync(root, { recursive: true, force: true });
