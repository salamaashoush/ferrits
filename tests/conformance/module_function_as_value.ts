// A function of one of node's modules read as a value: held in a variable,
// kept in an array beside others, and called later with nothing at the call
// saying which it was.
//
// What it takes is what the member takes, the options it reads among them,
// and those are read off whatever object the call hands it. Two reads of one
// function are two functions here, which `tests/divergent/` has for a global
// and nothing below asks about.
//
// It runs in a directory of its own beside the program, which it makes and
// removes, and removes first in case a run before it did not get that far.
import * as fs from "node:fs";
import { rmSync } from "node:fs";
import * as fsp from "node:fs/promises";
import { mkdir } from "node:fs/promises";
import * as path from "node:path";

const root = "./module-function-as-value-conformance";
fs.rmSync(root, { recursive: true, force: true });
fs.mkdirSync(root);
const at = (a: string, b = ""): string => (b === "" ? path.join(root, a) : path.join(root, a, b));

// Held in a variable, with its options written where it is called, held in
// another, and left off.
const mk = fsp.mkdir;
console.log("made", (await mk(at("a", "b"), { recursive: true })) === at("a"));
console.log("again", await mk(at("a", "b"), { recursive: true }));
try {
  await mk(at("x", "y"));
} catch (error) {
  console.log("flat", (error as NodeJS.ErrnoException).code);
}
const mkSync = fs.mkdirSync;
const how = { recursive: true, mode: 0o700 };
console.log("sync", mkSync(at("c", "d"), how) === at("c"), fs.statSync(at("c", "d")).isDirectory());

// In an array of functions, each called the one way the array's type says.
fs.writeFileSync(at("f"), "content");
const steps: Array<(path: string) => Promise<unknown>> = [fsp.stat, fsp.readFile, fsp.readdir, fsp.unlink];
const results: string[] = [];
for (const step of steps) {
  try {
    const answer = await step(at("f"));
    results.push(typeof answer);
  } catch (error) {
    results.push((error as NodeJS.ErrnoException).code ?? "none");
  }
}
console.log("steps", results.join(" "), fs.existsSync(at("f")));

// The same function twice over, called with different options each time.
const removers = [fs.rmSync, fs.rmSync];
fs.writeFileSync(at("g"), "x");
removers[0]?.(at("g"));
removers[1]?.(at("g"), { force: true });
removers[1]?.(at("a"), { recursive: true });
console.log("removed", fs.existsSync(at("g")), fs.existsSync(at("a")));

const list = fs.readdirSync;
console.log("listed", list(root).join(" "), list(root, { recursive: true }).join(" "));
const copy = fs.cpSync;
copy(at("c"), at("e"), { recursive: true });
console.log("copied", list(at("e")).join(" "));

// Passed to a function that calls what it is handed.
async function twice(run: (path: string, options?: { recursive?: boolean }) => Promise<unknown>, dir: string): Promise<string> {
  const first = await run(dir, { recursive: true });
  const second = await run(dir, { recursive: true });
  return `${typeof first} ${typeof second}`;
}
console.log("passed", await twice(fsp.mkdir, at("h", "i")));

// Imported by its own name rather than read off the namespace, as a value
// and called with options spread from another object.
const byName = mkdir;
console.log("named", (await byName(at("j", "k"), { recursive: true })) === at("j"));
const gone = { recursive: true, force: true };
rmSync(at("j"), { ...gone });
console.log("spread", fs.existsSync(at("j")));

fs.rmSync(root, { recursive: true, force: true });
