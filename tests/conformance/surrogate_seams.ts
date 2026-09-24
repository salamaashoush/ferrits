// A string holds a lone surrogate as the three bytes WTF-8 gives it, so two
// halves that meet are one code point and have to be written as one: every
// way a program can put a high surrogate beside a low one answers the string
// the pair spells, which compares, hashes and prints as it. Where a string
// leaves as bytes, to a buffer, a file, a hash or the console, a lone half is
// U+FFFD as it is in node; inside a container it prints as its escape, and
// `normalize`, `encodeURIComponent` and `decodeURIComponent` treat it as
// node's do.
import { writeFileSync, readFileSync, unlinkSync } from "node:fs";
import { createHash } from "node:crypto";

const hi = String.fromCharCode(0xd83d), lo = String.fromCharCode(0xde00);
const pair = "\u{1F600}";
function enc(s: string): string {
  try {
    return encodeURIComponent(s);
  } catch {
    return "malformed";
  }
}
function show(label: string, s: string): void {
  const units: string[] = [];
  for (let i = 0; i < s.length; i++) units.push(s.charCodeAt(i).toString(16));
  console.log(label, s.length, s === pair || s.includes(pair), units.join(" "), [...s].length, JSON.stringify(s), enc(s));
}
show("concat", hi + lo);
show("concat3", "a" + hi + lo + "b");
show("template", `${hi}${lo}`);
show("template2", `x${hi}${lo}y`);
let acc = "start";
acc += hi;
acc += lo;
show("append", acc);
let big = "x".repeat(100);
big = big + hi;
big = big + lo;
show("rope", big.slice(98));
show("method", hi.concat(lo));
show("join", [hi, lo].join(""));
show("join-sep", ["a" + hi, lo + "b"].join(""));
show("repeat", (lo + hi).repeat(2));
show("padStart", lo.padStart(2, hi));
show("padEnd", hi.padEnd(2, lo));
show("replace", ("A" + lo).replace("A", hi));
show("fromCharCode", String.fromCharCode(0xd83d, 0xde00));
show("json", JSON.parse('"\\ud83d\\ude00"'));
show("json-split", (JSON.parse('"\\ud83d"') as string) + (JSON.parse('"\\ude00"') as string));
show("literal", "\ud83d" + "\ude00");
const parts = pair.split("");
show("split-join", parts.join(""));
show("split-concat", parts[0]! + parts[1]!);
console.log(hi + lo === pair, (hi + lo).codePointAt(0), [hi + lo].includes(pair), new Set([hi + lo, pair]).size);
const m = new Map<string, number>([[pair, 1]]);
console.log(m.get(hi + lo), (hi + lo).localeCompare(pair), (hi + lo).normalize() === pair);

const low = String.fromCharCode(0xdc00);
const s = "a" + hi + "b" + low + "c" + hi + low;
const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
console.log(hex(Buffer.from(s)), Buffer.byteLength(s), hex(new TextEncoder().encode(s)));
const into = new Uint8Array(16);
const r = new TextEncoder().encodeInto(s, into);
console.log(r.read, r.written, hex(into));
writeFileSync("surrogate_seams_probe.txt", s);
console.log(hex(readFileSync("surrogate_seams_probe.txt")));
unlinkSync("surrogate_seams_probe.txt");
console.log(createHash("sha256").update(s).digest("hex").slice(0, 16));
console.log([hi, low, s, hi + low], { k: low });
console.log(s.normalize().length, s.normalize("NFD") === s, (hi + "e\u0301").normalize().length);
console.log(s.isWellFormed(), s.toWellFormed().length, [...s.toWellFormed()].length);
try { encodeURIComponent(s); } catch (e) { console.log((e as Error).name); }
console.log(new Blob([s]).size);
try {
  decodeURIComponent("%E0");
} catch (e) {
  console.log((e as Error).name, (e as Error).message, e instanceof URIError);
}
