import { File as BufferFile, Blob as BufferBlob } from "node:buffer";

// `File`, and a `CryptoKey` crossing a structured clone.
//
// A `File` is a `Blob` with a name and a modification time and nothing else,
// so `runtime/blob.c` holds one object for both and the two are separate types
// only so that `blob.name` is not a thing a program can write. That a `File`
// is assignable to a `Blob` is the other half of the same fact: everything
// that takes a blob takes a file.
//
// A `CryptoKey` copies its material, which node does too and which a
// *non-extractable* key takes as well: what `extractable` governs is
// `exportKey`, and a clone hands the material to another thread rather than to
// the program.

const f = new File(["hello", " world"], "a.txt", { type: "text/plain", lastModified: 5 });
console.log(f.name, f.size, f.type, f.lastModified);
console.log(await f.text());

// Everything a blob has, over the same object. A slice of a file is a `Blob`
// and not a file: the name and the time belong to the whole.
const cut = f.slice(0, 5);
console.log(cut.size, await cut.text());
console.log(new Uint8Array(await f.arrayBuffer()).length, (await f.bytes()).length);

// A file where a blob is wanted, which needs no conversion.
function sizeOf(b: Blob): number {
  return b.size;
}
console.log(sizeOf(f));
const wrapped = new Blob([f], { type: "x/y" });
console.log(wrapped.size, wrapped.type, await wrapped.text());
const mixed: Blob[] = [f, new Blob(["d"])];
console.log(mixed.map((b) => b.size).join(","));

// The copy, which carries the name and the time and is its own object.
const copy = structuredClone(f);
console.log(copy.name, copy.size, copy.type, copy.lastModified, copy === f);
console.log(await copy.text());
const pair = structuredClone({ a: f, b: f });
console.log(pair.a === pair.b, pair.a.name);

// A key, and the copy decrypting what the original encrypted.
const key = await crypto.subtle.generateKey(
  { name: "AES-GCM", length: 256 },
  true,
  ["encrypt", "decrypt"],
);
const twin = structuredClone(key);
console.log(twin.type, twin.extractable, twin.usages.join(","), twin === key);
const iv = new Uint8Array(12);
const sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode("secret"));
const opened = await crypto.subtle.decrypt({ name: "AES-GCM", iv }, twin, sealed);
console.log(new TextDecoder().decode(new Uint8Array(opened)));

// A key the program may not export still clones, and the copy is as
// unexportable as the original.
const sealedKey = await crypto.subtle.generateKey(
  { name: "AES-GCM", length: 256 },
  false,
  ["encrypt"],
);
console.log(structuredClone(sealedKey).extractable);
const keys = structuredClone({ one: key, two: key });
console.log(keys.one === keys.two);

// The same two classes named through `node:buffer` rather than as globals,
// and under a name of the program's own: an aliased builtin class read as
// "unknown class" before, which is a program `tsc` accepts.
const named = new BufferFile(["z"], "z.txt", { type: "t/z", lastModified: 3 });
console.log(named.name, named.type, named.lastModified, named.size);
console.log(new BufferBlob(["zz"]).size);

export {};
