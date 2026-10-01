// An empty array a handler or a map answers is read as the array the
// position wants: `readdir(d).catch(() => [])` and `Array.from({ length },
// () => ({ data: [] }))` under an annotation.

import { readdir } from "node:fs/promises";
async function list(dir: string): Promise<string[]> {
  return await readdir(dir).catch(() => []);
}
list("/nonexistent-dir-xyz").then((xs) => console.log(xs.length));
list(".").then((xs) => console.log(xs.length >= 0));

interface Bin { data: Uint8Array[]; files: string[]; weight: number }
const bins: Bin[] = Array.from({ length: 3 }, () => ({ data: [], files: [], weight: 0 }));
bins[1]!.files.push("x");
const parts: string[][] = Array.from({ length: 2 }, () => []);
parts[0]!.push("a");
console.log(bins.map((b) => b.files.length), parts);
