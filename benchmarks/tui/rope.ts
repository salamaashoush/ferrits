// What an edit costs on a file, against what it cost before.
//
//   ferrits --release benchmarks/tui/rope.ts -o /tmp/rope && /tmp/rope
//
// The "before" is not a memory: it is the same `string[][]` document `TextArea`
// held, written out below so the comparison survives the code it replaced.
// Both halves are given the same fifty thousand lines and the same edits.
//
// What the shape of the answer has to be: an edit near the top of a large file
// costs what an edit anywhere else does. The old document rebuilt its array on
// every edit that crossed a line end, so it did not care where the edit was and
// paid for the whole file each time.
import { performance } from "node:perf_hooks";
import { graphemes } from "ferrits:tui";
import { Rope, TextBuffer } from "ferrits:tui/widgets";

const N = 50000;
const EDITS = 2000;

const source: string[] = [];
for (let i = 0; i < N; i++) {
  source.push(`  const value${i} = compute(${i}, "a string of about the width real code has");`);
}
const text = source.join("\n");

function us(ms: number, n: number): string {
  return ((ms * 1000) / n).toFixed(2).padStart(9);
}

/// The document `TextArea` used to be: an array of lines, each an array of
/// grapheme clusters, rebuilt whenever an edit crossed a line end.
class Lines {
  rows: string[][];

  constructor(text: string) {
    this.rows = [];
    for (const line of text.split("\n")) this.rows.push(graphemes(line));
  }

  /// `TextArea.insert` with a newline in it, which is the whole of why this is
  /// O(n): the array is built again from both halves of itself.
  breakLine(row: number, col: number): void {
    const line = this.rows[row]!;
    const head = line.slice(0, col);
    const tail = line.slice(col);
    const built: string[][] = [];
    for (let r = 0; r < row; r++) built.push(this.rows[r]!);
    built.push(head);
    built.push(tail);
    for (let r = row + 1; r < this.rows.length; r++) built.push(this.rows[r]!);
    this.rows = built;
  }
}

console.log(`${N} lines, ${EDITS} edits each\n`);

let t0 = performance.now();
const old = new Lines(text);
let t1 = performance.now();
const oldLoad = t1 - t0;

t0 = performance.now();
const buffer = new TextBuffer(text);
t1 = performance.now();
const newLoad = t1 - t0;

console.log(`load                     before ${oldLoad.toFixed(1).padStart(7)} ms   after ${newLoad.toFixed(1).padStart(7)} ms`);
console.log(`tree depth                                      ${`${buffer.rope.depth}`.padStart(13)}`);
console.log("");

// An edit at the top. The old shape copies fifty thousand array slots to do it
// and the new one copies one leaf.
t0 = performance.now();
for (let i = 0; i < EDITS; i++) old.breakLine(0, 0);
t1 = performance.now();
const oldTop = t1 - t0;

t0 = performance.now();
for (let i = 0; i < EDITS; i++) {
  buffer.moveTo(0, 0, false);
  buffer.insert("\n");
}
t1 = performance.now();
const newTop = t1 - t0;
console.log(`insert at the top       before ${us(oldTop, EDITS)} us   after ${us(newTop, EDITS)} us   ${(oldTop / newTop).toFixed(0)}x`);

// And at the bottom, which the old shape charged the same for: the copy is the
// whole array either way, and that it had nothing to move is not something an
// array rebuilt from its two halves can notice.
t0 = performance.now();
for (let i = 0; i < EDITS; i++) old.breakLine(old.rows.length - 1, 0);
t1 = performance.now();
const oldBottom = t1 - t0;

t0 = performance.now();
for (let i = 0; i < EDITS; i++) {
  buffer.moveTo(buffer.rows - 1, 0, false);
  buffer.insert("\n");
}
t1 = performance.now();
const newBottom = t1 - t0;
console.log(`insert at the bottom    before ${us(oldBottom, EDITS)} us   after ${us(newBottom, EDITS)} us   ${(oldBottom / newBottom).toFixed(0)}x`);

// Typing inside a line, moving on rather than growing one line to two thousand
// characters: that is what a keystroke is, and it must not touch the tree.
const typed = new TextBuffer(text);
t0 = performance.now();
for (let i = 0; i < EDITS; i++) {
  typed.moveTo((i * 17) % N, 4, false);
  typed.insert("a");
}
t1 = performance.now();
console.log(`typing inside a line                            after ${us(t1 - t0, EDITS)} us`);

// Two cursors at opposite ends of one buffer, which is what a split is and what
// a gap buffer turns back into a copy of the file per keystroke. A different
// line each time at each end, so what is measured is the distance between them
// and not one line growing to two thousand characters.
const both = new TextBuffer(text);
t0 = performance.now();
for (let i = 0; i < EDITS; i++) {
  const near = (i / 2) % 400;
  both.moveTo(i % 2 === 0 ? near : both.rows - 1 - near, 4, false);
  both.insert("z");
}
t1 = performance.now();
console.log(`alternating ends                                after ${us(t1 - t0, EDITS)} us`);

// Reading, which is what a frame does: forty consecutive lines, in one walk.
const read = new TextBuffer(text);
t0 = performance.now();
let sum = 0;
for (let i = 0; i < 20000; i++) sum += read.line((i * 7) % N).length;
t1 = performance.now();
console.log(`one line                                        after ${us(t1 - t0, 20000)} us`);

t0 = performance.now();
for (let i = 0; i < 20000; i++) sum += read.slice((i * 13) % (N - 40), ((i * 13) % (N - 40)) + 40).length;
t1 = performance.now();
console.log(`a forty-line viewport                           after ${us(t1 - t0, 20000)} us`);

// Undo, which has to be able to take back every one of them.
const undone = new TextBuffer(text);
for (let i = 0; i < EDITS; i++) {
  undone.moveTo(0, 0, false);
  undone.insert("x\n");
}
t0 = performance.now();
let steps = 0;
while (undone.undoStep()) steps++;
t1 = performance.now();
console.log(`undo, ${`${steps}`.padStart(4)} steps                                 ${us(t1 - t0, steps)} us`);
console.log(`document restored: ${undone.value === text}  (${sum > 0})`);

// The tree stays shallow, which is the whole claim: an edit is its depth.
const grown = new Rope(text);
for (let i = 0; i < 20000; i++) grown.replace((i * 7) % grown.lines, (i * 7) % grown.lines, ["inserted"]);
console.log(`depth after 20000 scattered inserts: ${grown.depth} over ${grown.lines} lines`);
