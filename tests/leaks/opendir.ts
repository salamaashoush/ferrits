// A directory opened, walked and dropped, at two sizes.
//
//   ./target/release/tsllvm build --stats examples/leaks/opendir.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes. A `Dir` owns two
// things a walk could lose: the directory handle the platform gave it, which
// is a descriptor, and the path it answers, which every `Dirent` it hands over
// also carries. Both are released when the last reference to the handle goes,
// so a walk that never calls `close` still gives the descriptor back.
//
// The three shapes are the three a program writes: read to the end and close,
// close early with entries left, and let the handle go without closing it at
// all.
import { mkdirSync, opendirSync, rmSync, writeFileSync } from "node:fs";
import { opendir } from "node:fs/promises";

const TURNS = Number(process.argv[2] ?? "200");

// A directory of this program's own, so the count does not depend on what the
// working directory happened to hold.
const root = "./opendir-leaks.tmp";
rmSync(root, { recursive: true, force: true });
mkdirSync(root);
for (let i = 0; i < 8; i++) writeFileSync(root + "/f" + i + ".txt", "x");
mkdirSync(root + "/nested");

async function main(): Promise<void> {
  let seen = 0;
  for (let i = 0; i < TURNS; i++) {
    const d = opendirSync(root);
    let e = d.readSync();
    while (e !== null) {
      seen += e.name.length;
      e = d.readSync();
    }
    d.closeSync();

    // Closed with entries still unread, which is what a search that found what
    // it wanted does.
    const early = opendirSync(root);
    const first = early.readSync();
    if (first !== null) seen += first.name.length;
    early.closeSync();

    // Never closed. The handle goes when the last reference to it does, and
    // the descriptor with it.
    const dropped = opendirSync(root);
    seen += dropped.path.length;

    // The same three through the promise half, whose work item holds a
    // reference of its own across the pool thread.
    const async_ = await opendir(root);
    let entry = await async_.read();
    while (entry !== null) {
      seen += entry.name.length;
      entry = await async_.read();
    }
    await async_.close();

    const walked = await opendir(root);
    for await (const each of walked) seen += each.name.length;
  }
  console.log("seen:", seen > 0);
}

await main();
rmSync(root, { recursive: true, force: true });
