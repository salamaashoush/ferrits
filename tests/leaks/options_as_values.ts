// Options held in values, a module's functions held as values, and a module
// behind an interface, every turn.
//
//   ./target/release/ferrits build --stats tests/leaks/options_as_values.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. An options
// object written at the call makes nothing; one held in a value is an object
// like any other, and what reads it must leave its count where it found it.
// The interface is the case with something of its own to release: the
// witness is made where the module is handed over, here once a turn, and
// `mkdir` under `recursive` answers a string the first time and nothing
// after, so a turn releases one of each.
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";

interface Io {
  mkdir(path: string, options?: { recursive: true }): Promise<unknown>;
  rm(path: string, options: { force: true }): Promise<void>;
  writeFile(file: string, data: Uint8Array, options: { mode: number; flag?: "wx" }): Promise<void>;
}

const root = "./options-as-values-leaks";
fs.rmSync(root, { recursive: true, force: true });
fs.mkdirSync(root);
const N = Number(process.argv[2] ?? "1000");
const bytes = new TextEncoder().encode("some bytes");
let n = 0;

// Read off a value as the program runs, and off its type while compiling.
const nested = { recursive: true };
const text: { encoding: "utf8" } = { encoding: "utf8" };
const typed: { withFileTypes: true } = { withFileTypes: true };
for (let i = 0; i < N; i++) {
  const made = fs.mkdirSync(root + "/a/b", nested);
  n += made === undefined ? 0 : made.length;
  const how = i % 2 === 0 ? { mode: 0o600 } : { mode: 0o644, flag: "w" };
  fs.writeFileSync(root + "/a/b/f", bytes, how);
  fs.writeFileSync(root + "/a/b/g", "text", { ...how });
  n += fs.readFileSync(root + "/a/b/f", text).length;
  n += fs.readdirSync(root + "/a/b", typed).length;
  n += fs.readdirSync(root, { ...nested }).length;
  try {
    fs.writeFileSync(root + "/a/b/f", bytes, { mode: 0o600, flag: "wx" });
  } catch (e) {
    n += e instanceof Error ? 1 : 0;
  }
  fs.rmSync(root + "/a", { ...nested, force: true });
}
console.log(n);

// Functions held as values, in a variable and in an array.
const mk = fs.mkdirSync;
const removers = [fs.rmSync, fs.rmSync];
let called = 0;
for (let i = 0; i < N; i++) {
  const made = mk(root + "/c/d", { recursive: true });
  called += made === undefined ? 0 : 1;
  const promised = fsp.mkdir;
  called += (await promised(root + "/c/d", nested)) === undefined ? 1 : 0;
  removers[i % 2]?.(root + "/c", { recursive: true, force: true });
}
console.log(called);

// The module behind an interface, handed over anew each turn.
let through = 0;
for (let i = 0; i < N; i++) {
  const io: Io = fsp;
  const made = await io.mkdir(root + "/e/f", { recursive: true });
  through += typeof made === "string" ? made.length : 0;
  through += (await io.mkdir(root + "/e/f", { recursive: true })) === undefined ? 1 : 0;
  await io.writeFile(root + "/e/f/h", bytes, { mode: 0o600, flag: "wx" });
  try {
    await io.writeFile(root + "/e/f/h", bytes, { mode: 0o600, flag: "wx" });
  } catch (e) {
    through += e instanceof Error ? 1 : 0;
  }
  const { rm } = io;
  await rm(root + "/e/f/h", { force: true });
  await io.rm(root + "/e/f/h", { force: true });
  fs.rmSync(root + "/e", { recursive: true });
}
console.log(through);

fs.rmSync(root, { recursive: true, force: true });
