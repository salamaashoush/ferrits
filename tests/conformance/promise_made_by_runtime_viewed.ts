// A promise the runtime made, read as a promise of another type. What it
// settles with is still the value its own type says: bytes are a
// `Uint8Array` and a listing is an array, whichever type the promise was
// held at when it was awaited.
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";

const file = "./promise-made-by-runtime-viewed.txt";
fs.writeFileSync(file, "twelve bytes");

const bytes: Promise<unknown> = fsp.readFile(file);
const read = await bytes;
console.log("bytes", read instanceof Uint8Array, Array.isArray(read), typeof read);
if (read instanceof Uint8Array) console.log("length", read.length);

const names: Promise<unknown> = fsp.readdir(".");
const listed = await names;
console.log("names", listed instanceof Uint8Array, Array.isArray(listed), typeof listed);

// The same through a function held at a type that answers `unknown`.
const reader: (path: string) => Promise<unknown> = fsp.readFile;
const again = await reader(file);
console.log("held", again instanceof Uint8Array, again instanceof Uint8Array ? again[0] : -1);

// And through `Promise.all`, whose array the runtime makes too.
const both: Promise<unknown> = Promise.all([fsp.readFile(file, "utf8"), fsp.readFile(file, "utf8")]);
console.log("all", Array.isArray(await both));

fs.rmSync(file);
