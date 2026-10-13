// engine-lacks: wasi file modes, which a `stat` there answers without permission bits
// An options object is a value like any other: written out at the call,
// held in a variable, taken as a parameter, chosen by a condition or spread
// from another. Node reads each option off whichever arrives.
//
// What decides how one is read here is its type. A member typed `true` or
// `"utf8"` is known where the call is compiled, whatever variable holds the
// object, which is also what picks the overload: `withFileTypes: true` in a
// typed constant answers `Dirent`s. One typed `boolean` or `number` is read
// as the program runs, and one that may be missing takes node's default
// where it is.
//
// It runs in a directory of its own beside the program, which it makes and
// removes, and removes first in case a run before it did not get that far.
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";
import * as path from "node:path";

const root = "./options-as-values-conformance";
fs.rmSync(root, { recursive: true, force: true });
fs.mkdirSync(root);
const at = (a: string, b = ""): string => (b === "" ? path.join(root, a) : path.join(root, a, b));
const mode = (file: string): string => (fs.statSync(file).mode & 0o777).toString(8);
const code = (error: unknown): string => (error as NodeJS.ErrnoException).code ?? "none";
// True, and nothing while compiling can know it.
const deep = process.argv.length < 9;

// Held in a variable, where `true` has widened to `boolean`.
const nested = { recursive: true };
console.log("variable", fs.mkdirSync(at("a", "b"), nested) === at("a"));
const flat = { recursive: false };
try {
  fs.mkdirSync(at("x", "y"), flat);
} catch (error) {
  console.log("flat", code(error));
}

// A parameter that may be absent, holding a member that may be.
function make(dir: string, options?: { recursive: boolean; mode?: number }): string | undefined {
  return fs.mkdirSync(dir, options);
}
try {
  make(at("p", "q"));
} catch (error) {
  console.log("absent", code(error));
}
console.log("present", make(at("p", "q"), { recursive: true }) === at("p"));
console.log("moded", make(at("m"), { recursive: false, mode: 0o700 }), mode(at("m")));

// Chosen by a condition: one or nothing, and one of two with different
// members.
const either = deep ? { recursive: true } : undefined;
console.log("chosen", fs.mkdirSync(at("c", "d"), either) === at("c"));
const one = deep ? { recursive: true, mode: 0o750 } : { recursive: false };
console.log("merged", fs.mkdirSync(at("e", "f"), one) === at("e"), mode(at("e", "f")));

// Spread from another, into the call and into a variable.
const base = { recursive: true };
console.log("spread", fs.mkdirSync(at("s", "t"), { ...base, mode: 0o700 }) === at("s"), mode(at("s", "t")));
const widened = { ...base, force: true };
fs.rmSync(at("s"), widened);
console.log("removed", fs.existsSync(at("s")));
fs.rmSync(at("nothing"), { ...widened });
try {
  fs.rmSync(at("nothing"), { force: !deep });
} catch (error) {
  console.log("unforced", code(error));
}
try {
  fs.rmSync(at("a"), { recursive: !deep });
} catch (error) {
  console.log("flat rm", (error as Error).message.split(":")[0]);
}

// A mode that is a number and a flag that is a literal type and may be
// missing, over a string and over bytes.
function put(file: string, data: Uint8Array | string, options: { mode: number; flag?: "wx" }): void {
  if (typeof data === "string") fs.writeFileSync(file, data, options);
  else fs.writeFileSync(file, data, options);
}
put(at("f1"), "one", { mode: 0o640 });
console.log("put", fs.readFileSync(at("f1"), "utf8"), mode(at("f1")));
put(at("f1"), new TextEncoder().encode("two"), { mode: 0o600 });
console.log("again", fs.readFileSync(at("f1"), "utf8"), mode(at("f1")));
try {
  put(at("f1"), "three", { mode: 0o600, flag: "wx" });
} catch (error) {
  console.log("exclusive", code(error));
}
// A flag the run decides, and the two things node refuses of one.
const appending: { flag: string } = { flag: deep ? "a" : "w" };
fs.writeFileSync(at("f1"), "!", appending);
console.log("appended", fs.readFileSync(at("f1"), "utf8"));
fs.writeFileSync(at("f1"), "TW", { flag: deep ? "r+" : "w" });
console.log("in place", fs.readFileSync(at("f1"), "utf8"));
try {
  fs.writeFileSync(at("f2"), "x", { flag: deep ? "zz" : "w" });
} catch (error) {
  console.log("bad flag", code(error), (error as Error).name, (error as Error).message);
}
try {
  fs.writeFileSync(at("f2"), "x", { mode: deep ? -1 : 0 });
} catch (error) {
  console.log("bad mode", code(error), (error as Error).name, (error as Error).message);
}
console.log("untouched", fs.existsSync(at("f2")));

// An encoding held as a literal type, one of node's names held as a value,
// and an options object naming none.
const text: { encoding: "utf8" } = { encoding: "utf8" };
const read: string = fs.readFileSync(at("f1"), text);
console.log("text", read);
const spelled: BufferEncoding = deep ? "hex" : "base64";
console.log("named", fs.readFileSync(at("f1"), spelled), fs.readFileSync(at("f1"), { encoding: spelled }));
const raw: Buffer = fs.readFileSync(at("f1"), {});
console.log("bytes", raw.length);
fs.writeFileSync(at("f4"), "6f6b", { encoding: spelled });
console.log("decoded", fs.readFileSync(at("f4"), "utf8"));

// `withFileTypes` held as a literal type picks what the listing answers, and
// `recursive` beside it is whatever the run says.
const typed: { withFileTypes: true } = { withFileTypes: true };
console.log("entries", fs.readdirSync(root, typed).map((entry) => `${entry.name}:${entry.isDirectory()}`).join(" "));
const walk = { recursive: deep };
console.log("names", fs.readdirSync(at("a"), walk).join(" "), fs.readdirSync(root, { ...walk }).length);
const missing = { throwIfNoEntry: !deep };
console.log("stat", fs.statSync(at("gone"), missing) === undefined, fs.statSync(at("f1"), missing)?.size);

// The promise half reads the same options the same way.
console.log("promised", (await fsp.mkdir(at("g", "h"), nested)) === at("g"), await fsp.mkdir(at("g", "h"), nested));
await fsp.writeFile(at("f3"), "four", { mode: 0o604, ...appending });
console.log("written", await fsp.readFile(at("f3"), text), mode(at("f3")));
console.log("listed", (await fsp.readdir(at("g"), typed)).map((entry) => entry.name).join(" "));
try {
  await fsp.writeFile(at("f3"), new Uint8Array(1), { mode: 0o600, flag: "wx" });
} catch (error) {
  console.log("exclusive", code(error));
}
try {
  await fsp.writeFile(at("f5"), "x", { flag: deep ? "zz" : "w" });
} catch (error) {
  console.log("bad flag", code(error), (error as Error).name);
}
try {
  await fsp.mkdir(at("f5"), { mode: deep ? 1.5 : 0 });
} catch (error) {
  console.log("bad mode", code(error), (error as Error).message);
}
await fsp.rm(at("g"), widened);
console.log("cleared", fs.existsSync(at("g")));

fs.rmSync(root, { recursive: true, force: true });
