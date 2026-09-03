// A word-count utility: reads files named on the command line, or reports
// usage. Exercises argv, fs, string methods, arrays, closures and exceptions.
import { readFileSync, existsSync } from "node:fs";
import { basename } from "node:path";

interface Counts { lines: number; words: number; bytes: number; name: string; }

function count(text: string, name: string): Counts {
  const lines = text.split("\n").length - 1;
  const words = text
    .replaceAll("\n", " ")
    .replaceAll("\t", " ")
    .split(" ")
    .filter((w) => w.length > 0).length;
  return { lines: lines, words: words, bytes: text.length, name: name };
}

function pad(n: number, w: number): string {
  return String(n).padStart(w, " ");
}

const args = process.argv.slice(2);
if (args.length === 0) {
  console.error("usage: wc <file>...");
  process.exit(1);
}

const all: Counts[] = [];
for (const file of args) {
  if (!existsSync(file)) {
    console.error("wc: " + file + ": no such file");
    continue;
  }
  try {
    all.push(count(readFileSync(file, "utf8"), basename(file)));
  } catch (e) {
    console.error("wc: " + (e instanceof Error ? e.message : String(e)));
  }
}

for (const c of all) {
  console.log(pad(c.lines, 6) + pad(c.words, 7) + pad(c.bytes, 8) + " " + c.name);
}
if (all.length > 1) {
  const tl = all.reduce((a, c) => a + c.lines, 0);
  const tw = all.reduce((a, c) => a + c.words, 0);
  const tb = all.reduce((a, c) => a + c.bytes, 0);
  console.log(pad(tl, 6) + pad(tw, 7) + pad(tb, 8) + " total");
}
