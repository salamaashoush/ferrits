// engine-lacks: browser a file system that holds a symlink, the one in a page being memory
// `fsPromises.glob`: an async generator over the walk `fs.globSync` makes.
//
// What is held here beyond the results is when things happen. Node's is a
// generator that awaits a read of the tree, so nothing runs until it is
// stepped, everything else that is waiting runs before the first result, and
// between two results out of one directory there is no read and so only the
// turns the `yield`s themselves cost. A program awaiting something beside the
// loop sees every one of those, and the lines below with `t0 t1` in them are
// that program.
//
// Everything is under a directory this makes and removes, and removes first
// in case an earlier run died holding it.
import * as fs from "node:fs";
import type { Dirent } from "node:fs";
import { glob } from "node:fs/promises";
import * as fsp from "node:fs/promises";
import { join, relative } from "node:path";
import { tmpdir } from "node:os";

const base = join(tmpdir(), "ferrits-fs-promises-glob");
fs.rmSync(base, { recursive: true, force: true });
for (const d of ["packages/core/src", "packages/cli/src", "apps/web", "node_modules/dep", ".config"]) {
  fs.mkdirSync(join(base, d), { recursive: true });
}
for (const f of [
  "package.json", "notes.md", ".npmrc",
  "packages/core/package.json", "packages/core/src/index.ts", "packages/cli/package.json", "packages/cli/src/main.ts",
  "apps/web/package.json", "apps/web/page.tsx", "node_modules/dep/package.json", ".config/settings.json",
]) {
  fs.writeFileSync(join(base, f), "");
}
fs.symlinkSync("packages/core", join(base, "core"));

const collect = async (source: AsyncIterable<string>): Promise<string> => {
  const out: string[] = [];
  for await (const path of source) out.push(path);
  return JSON.stringify(out);
};
const show = (d: Dirent): string =>
  `${relative(base, d.parentPath) || "."}|${d.name}|${d.isDirectory() ? "dir" : d.isSymbolicLink() ? "link" : "file"}`;

// A namespace held as a value and the member called through it, which is how
// a program that picks its file system at run time reaches this.
const builtin = { fsp };
async function directories(dir: string, pattern: string, exclude: string[]): Promise<string[]> {
  const paths: string[] = [];
  const entries = builtin.fsp.glob(pattern, { cwd: dir, exclude, withFileTypes: true });
  for await (const entry of entries) {
    if (!entry.isDirectory() && !entry.isSymbolicLink()) continue;
    paths.push(relative(dir, join(entry.parentPath, entry.name)).split("\\").join("/"));
  }
  return paths;
}

const log: string[] = [];
async function ticker(name: string, turns: number): Promise<void> {
  for (let i = 0; i < turns; i++) {
    await null;
    log.push(name + i);
  }
}

// Inside a function rather than at the top of the module, because the lines
// about turns need an `await` that parks a task. The top level's is not one
// here: it lets everything that is waiting run before it carries on, whatever
// the loop is over, which is a difference from node this file is not about.
async function main(): Promise<void> {
  // The results, in the walk's order, for the shapes a pattern has.
  console.log(await collect(glob("*", { cwd: base })));
  console.log(await collect(glob("**/package.json", { cwd: base })));
  console.log(await collect(glob("packages/*/src/*.ts", { cwd: base })));
  console.log(await collect(glob("{apps,packages}/**/*.{ts,tsx}", { cwd: base })));
  console.log(await collect(glob("p?ckage.[jx]son", { cwd: base })));
  console.log(await collect(glob("core/**", { cwd: base })));
  console.log(await collect(glob(["*.md", "apps/*/*.tsx", "*.md"], { cwd: base })));
  console.log(await collect(glob("**/nothing.*", { cwd: base })));
  console.log(await collect(glob(join(base, "apps/*/*"))).then((s) => s.split(base).join("<base>")));

  // `exclude`, as patterns and as a function, and the entries under
  // `withFileTypes`.
  console.log(await collect(glob("**/package.json", { cwd: base, exclude: ["node_modules/**", "apps"] })));
  console.log(await collect(glob("**", { cwd: base, exclude: (name) => name === "node_modules" || name === "src" })));
  console.log(JSON.stringify(await directories(base, "packages/*", ["**/node_modules/**"])));
  console.log(JSON.stringify(await directories(base, "**", ["**/node_modules/**", "**/src"])));
  const typed: string[] = [];
  for await (const entry of glob("{core,apps}/*", { cwd: base, withFileTypes: true, exclude: (e) => e.name === "page.tsx" })) {
    typed.push(show(entry));
  }
  console.log(JSON.stringify(typed));
  console.log((await Array.fromAsync(glob("*.md", { cwd: base }))).length);

  // The function is asked as the walk reaches each name and not before: the
  // asking and the results come out in one order.
  const trace: string[] = [];
  for await (const path of glob("**/*.ts", {
    cwd: base,
    exclude: (name) => {
      trace.push(`ask ${name}`);
      return name === "node_modules";
    },
  })) {
    trace.push(`got ${path}`);
  }
  console.log(trace.join(", "));

  // Nothing is read until the first step, and a step that has been asked for
  // has not been answered.
  const stepped = glob("*.{json,md}", { cwd: base });
  log.push("made");
  const first = stepped.next();
  const second = stepped.next();
  log.push("asked");
  log.push(`first ${(await first).value}`);
  log.push(`second ${(await second).value}`);
  const third = await stepped.next();
  log.push(`third ${third.value} ${third.done}`);
  console.log(log.join(", "));

  // Something else awaiting, started before the loop: all of it runs before
  // the first result, which waits on a read.
  log.length = 0;
  const before = ticker("t", 8);
  for await (const path of glob("*", { cwd: base })) log.push(path);
  await before;
  console.log(log.join(" "));

  // And started inside it: between two results of one directory it gets the
  // turns the generators take to hand a value up, and no more.
  log.length = 0;
  let inside: Promise<void> | undefined;
  for await (const path of glob("*", { cwd: base })) {
    log.push(path);
    inside ??= ticker("u", 30);
  }
  await inside;
  console.log(log.join(" "));

  // A loop left early lets go of the walk where it stood.
  for await (const path of glob("**", { cwd: base })) {
    if (path === "packages") break;
    console.log("early", path);
  }

  // What the walk cannot do rejects the step that found out, not the call: a
  // `cwd` that is not a file's URL, and an `exclude` that throws.
  const refused = glob("*", { cwd: new URL("https://example.com/") });
  console.log("made");
  try {
    await refused.next();
  } catch (e) {
    const err = e as NodeJS.ErrnoException;
    console.log(err.name, err.code, err.message);
  }
  console.log(JSON.stringify(await refused.next()));
  const seen: string[] = [];
  try {
    for await (const path of glob("**", { cwd: base, exclude: (name) => { if (name === "packages") throw new RangeError("stop"); return false; } })) {
      seen.push(path);
    }
  } catch (e) {
    console.log((e as Error).name, (e as Error).message, JSON.stringify(seen));
  }

  fs.rmSync(base, { recursive: true, force: true });
  console.log(fs.existsSync(base));
}
await main();
