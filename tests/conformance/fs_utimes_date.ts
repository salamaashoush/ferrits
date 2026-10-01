// engine-lacks: browser a file system that keeps the times a program sets and holds a symlink, the one in a page being memory
// `utimes` and its siblings take a `Date` as well as seconds, and
// `symlink` takes the link's kind as a third argument.

import * as fs from "node:fs";
import { utimes, symlink, rm } from "node:fs/promises";
const dir = "ut-scratch-" + process.pid;
fs.mkdirSync(dir);
const file = `${dir}/f.txt`;
fs.writeFileSync(file, "x");
const when = new Date(Date.UTC(2020, 0, 2, 3, 4, 5));
fs.utimesSync(file, when, when);
console.log(fs.statSync(file).mtimeMs);
fs.utimesSync(file, 1_600_000_000, "1600000000.5");
console.log(fs.statSync(file).mtimeMs);
await utimes(file, when, 1_500_000_000);
console.log(fs.statSync(file).atimeMs, fs.statSync(file).mtimeMs);
fs.symlinkSync("f.txt", `${dir}/link`, "file");
await symlink("f.txt", `${dir}/link2`, undefined);
console.log(fs.readlinkSync(`${dir}/link`), fs.readlinkSync(`${dir}/link2`));
await rm(dir, { recursive: true });
