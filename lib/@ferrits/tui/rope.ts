// The document under an editor, and the cursor that moves over it.
//
// `TextArea` used to hold `string[][]` and rebuild it on every edit: `insert`
// copied the line, and anything crossing a line end rebuilt the whole array.
// That is right for a form field of two hundred characters and wrong for a
// file of fifty thousand lines, where it is 212 us a keystroke and does not
// care where in the file the keystroke was.
//
// What is here instead is a balanced tree whose leaves hold a run of lines, so
// an edit costs a walk of the tree's depth and a copy of one leaf rather than a
// copy of the document. A gap buffer would have answered the same benchmark and
// was rejected for a reason this brief makes concrete: splits put two cursors
// on one buffer, and two cursors far apart is exactly the case a gap buffer
// turns back into O(n) a keystroke.
//
// **Lines are strings and not cluster arrays.** Splitting fifty thousand lines
// into their grapheme clusters at load is two million strings and 68 ms; the
// cluster walk is 0.85 us a line and is only needed where a *cursor* is, which
// is three lines a frame. So it happens there, behind a small cache, and the
// tree itself never sees a cluster.
import { graphemes, widthOf } from "ferrits:tui";
import { Rect } from "./geometry.ts";

/// Lines to a leaf. Small enough that copying one is nothing, large enough
/// that a fifty-thousand-line document is eleven levels deep and not sixteen.
const LEAF = 32;

/// A branch's `lines` is never read and never written, so every branch shares
/// this one. A leaf is a node with no children, which is the test everything
/// below uses; there is no flag that could disagree with the shape.
const NOLINES: string[] = [];

class Node {
  lines: string[];
  left: Node | undefined;
  right: Node | undefined;
  count: number;
  height: number;

  constructor(lines: string[], left: Node | undefined, right: Node | undefined) {
    this.lines = lines;
    this.left = left;
    this.right = right;
    if (left === undefined || right === undefined) {
      this.count = lines.length;
      this.height = 1;
    } else {
      this.count = left.count + right.count;
      this.height = 1 + Math.max(left.height, right.height);
    }
  }

  get isLeaf(): boolean {
    return this.left === undefined;
  }
}

function leafOf(lines: string[]): Node {
  return new Node(lines, undefined, undefined);
}

function branch(l: Node, r: Node): Node {
  return new Node(NOLINES, l, r);
}

function rotateLeft(n: Node): Node {
  const r = n.right!;
  return branch(branch(n.left!, r.left!), r.right!);
}

function rotateRight(n: Node): Node {
  const l = n.left!;
  return branch(l.left!, branch(l.right!, n.right!));
}

/// One AVL rebalance, which is all a node whose children differ by two needs.
///
/// Nothing calls this with a larger difference: `join` recurses down the taller
/// side, so what comes back is within one of what was there.
function balance(n: Node): Node {
  if (n.isLeaf) return n;
  const l = n.left!;
  const r = n.right!;
  if (l.height > r.height + 1) {
    // A leaning inner child has to be straightened first, or the single
    // rotation moves the imbalance across rather than removing it.
    if (l.right!.height > l.left!.height) return rotateRight(branch(rotateLeft(l), r));
    return rotateRight(n);
  }
  if (r.height > l.height + 1) {
    if (r.left!.height > r.right!.height) return rotateLeft(branch(l, rotateRight(r)));
    return rotateLeft(n);
  }
  return n;
}

/// Two trees, concatenated, balanced.
function join(l: Node | undefined, r: Node | undefined): Node | undefined {
  if (l === undefined) return r;
  if (r === undefined) return l;
  // Two half-empty leaves become one. Without this a document edited across a
  // leaf boundary a few thousand times ends up as a tree of one-line leaves,
  // which is the shape with all of a tree's cost and none of its benefit.
  if (l.isLeaf && r.isLeaf && l.count + r.count <= LEAF) {
    return leafOf(l.lines.concat(r.lines));
  }
  if (l.height > r.height + 1) return balance(branch(l.left!, join(l.right, r)!));
  if (r.height > l.height + 1) return balance(branch(join(l, r.left)!, r.right!));
  return branch(l, r);
}

/// The first `i` lines.
function take(n: Node | undefined, i: number): Node | undefined {
  if (n === undefined || i <= 0) return undefined;
  if (i >= n.count) return n;
  if (n.isLeaf) return leafOf(n.lines.slice(0, i));
  const l = n.left!;
  if (i <= l.count) return take(l, i);
  return join(l, take(n.right, i - l.count));
}

/// Everything from line `i` on.
function drop(n: Node | undefined, i: number): Node | undefined {
  if (n === undefined || i >= n.count) return undefined;
  if (i <= 0) return n;
  if (n.isLeaf) return leafOf(n.lines.slice(i));
  const l = n.left!;
  if (i >= l.count) return drop(n.right, i - l.count);
  return join(drop(l, i), n.right);
}

/// A balanced tree over a slice of an array, built from the middle out so it
/// arrives balanced rather than being rotated into shape a line at a time.
function build(lines: string[], from: number, to: number): Node | undefined {
  const n = to - from;
  if (n <= 0) return undefined;
  if (n <= LEAF) return leafOf(lines.slice(from, to));
  const mid = from + Math.floor(n / 2);
  return branch(build(lines, from, mid)!, build(lines, mid, to)!);
}

/// A document as a tree of lines.
///
/// Every index is a line number and every line is a string with no `\n` in it,
/// which is what makes the whole structure a list: a document is its lines, and
/// the newlines between them are the joins rather than characters anything has
/// to count.
export class Rope {
  #root: Node | undefined;

  constructor(text: string) {
    const lines = text.split("\n");
    this.#root = build(lines, 0, lines.length);
  }

  static of(lines: string[]): Rope {
    const r = new Rope("");
    r.#root = build(lines, 0, lines.length);
    return r;
  }

  /// How many lines. Never zero: a document with nothing in it is one empty
  /// line, which is what a cursor needs somewhere to sit.
  get lines(): number {
    const n = this.#root;
    return n === undefined ? 1 : n.count;
  }

  /// The depth of the tree, which is what the benchmark reports and the only
  /// reason anything outside here would ask.
  get depth(): number {
    const n = this.#root;
    return n === undefined ? 0 : n.height;
  }

  line(i: number): string {
    let n = this.#root;
    if (n === undefined) return "";
    if (i < 0 || i >= n.count) return "";
    let at = i;
    while (!n.isLeaf) {
      const l: Node = n.left!;
      if (at < l.count) {
        n = l;
      } else {
        at -= l.count;
        n = n.right!;
      }
    }
    return n.lines[at]!;
  }

  /// One line, replaced. The hot path: typing inside a line is this and
  /// nothing else, so it walks to the leaf and writes, with no tree surgery
  /// and no allocation.
  ///
  /// In place, which is sound because nothing here shares a node between two
  /// trees: `take` and `drop` are only ever given disjoint ranges of a tree
  /// that is then discarded.
  setLine(i: number, text: string): void {
    let n = this.#root;
    if (n === undefined || i < 0 || i >= n.count) return;
    let at = i;
    while (!n.isLeaf) {
      const l: Node = n.left!;
      if (at < l.count) {
        n = l;
      } else {
        at -= l.count;
        n = n.right!;
      }
    }
    n.lines[at] = text;
  }

  /// Lines `[from, to)` replaced by `lines`, which is the whole of how the
  /// document changes shape: a newline typed is one line out and two in, and a
  /// deleted block is many out and one in.
  replace(from: number, to: number, lines: string[]): void {
    const head = take(this.#root, from);
    const tail = drop(this.#root, to);
    this.#root = join(join(head, build(lines, 0, lines.length)), tail);
  }

  slice(from: number, to: number): string[] {
    const out: string[] = [];
    collect(this.#root, from, to, out);
    return out;
  }

  get text(): string {
    return this.slice(0, this.lines).join("\n");
  }
}

/// The lines of a range, gathered in one walk rather than one descent each: a
/// viewport is forty consecutive lines and forty descents is forty times the
/// tree's depth for no reason.
function collect(n: Node | undefined, from: number, to: number, out: string[]): void {
  if (n === undefined || to <= 0 || from >= n.count || from >= to) return;
  if (n.isLeaf) {
    const a = Math.max(0, from);
    const b = Math.min(n.lines.length, to);
    for (let i = a; i < b; i++) out.push(n.lines[i]!);
    return;
  }
  const l = n.left!;
  collect(l, from, to, out);
  collect(n.right, from - l.count, to - l.count, out);
}

// ------------------------------------------------------------------- undo

/// One change, as what it removed and what it put there.
///
/// Both are held as text rather than as positions, because that is what makes
/// the pair symmetric: undo is the same operation with the two swapped, and
/// redo is the operation itself again. Nothing has to remember a direction.
export class Edit {
  readonly row: number;
  readonly col: number;
  readonly removed: string;
  readonly inserted: string;
  readonly fromRow: number;
  readonly fromCol: number;

  constructor(
    row: number,
    col: number,
    removed: string,
    inserted: string,
    fromRow: number,
    fromCol: number,
  ) {
    this.row = row;
    this.col = col;
    this.removed = removed;
    this.inserted = inserted;
    this.fromRow = fromRow;
    this.fromCol = fromCol;
  }
}

/// What an editor undoes in one step.
///
/// A step is a **group** and not an edit, because the unit a person means by
/// "undo" is not the unit the buffer changes in: an insert-mode session is one
/// step however many characters it was, and `dw` is one step however many
/// lines it crossed. `begin` and `commit` are what say where a group ends;
/// everything between them goes back together.
export class UndoStack {
  #done: Edit[][];
  #undone: Edit[][];
  #group: Edit[];
  /// How many `begin`s are outstanding, and not whether one is.
  ///
  /// A depth and not a flag because the callers nest: an editor's operator
  /// opens a step and then calls the buffer's own `insert`, which opens one
  /// too. With a flag the inner `commit` closed the outer step, so an insert
  /// of four characters undid one character at a time.
  #depth: number;
  /// A cap, because an editor left open for a week should not hold every
  /// keystroke of it. Zero for no limit.
  limit: number;

  constructor() {
    this.#done = [];
    this.#undone = [];
    this.#group = [];
    this.#depth = 0;
    this.limit = 2000;
  }

  get canUndo(): boolean {
    return this.#done.length > 0 || this.#group.length > 0;
  }
  get canRedo(): boolean {
    return this.#undone.length > 0;
  }
  get depth(): number {
    return this.#done.length;
  }

  /// Start a step. Nested calls are one step, so an operator that runs several
  /// edits through methods that each open one still undoes as a whole.
  begin(): void {
    if (this.#depth === 0) this.#close();
    this.#depth++;
  }

  commit(): void {
    if (this.#depth > 1) {
      this.#depth--;
      return;
    }
    this.#depth = 0;
    this.#close();
  }

  #close(): void {
    if (this.#group.length === 0) return;
    this.#done.push(this.#group);
    this.#group = [];
    if (this.limit > 0 && this.#done.length > this.limit) this.#done.shift();
  }

  /// A change happened. Anything that was undone is no longer reachable, which
  /// is what every editor does and what keeps the redo stack meaning one thing.
  record(e: Edit): void {
    this.#group.push(e);
    if (this.#undone.length > 0) this.#undone = [];
    // A change nobody opened a step around is a step of its own.
    if (this.#depth === 0) this.#close();
  }

  /// The last step, taken back off `done`, or `undefined`.
  popUndo(): Edit[] | undefined {
    this.#depth = 0;
    this.#close();
    return this.#done.pop();
  }

  pushRedo(group: Edit[]): void {
    this.#undone.push(group);
  }

  popRedo(): Edit[] | undefined {
    return this.#undone.pop();
  }

  pushDone(group: Edit[]): void {
    this.#done.push(group);
  }

  clear(): void {
    this.#done = [];
    this.#undone = [];
    this.#group = [];
    this.#depth = 0;
  }
}

// ----------------------------------------------------------------- buffer

/// How many rows keep their cluster split. The cursor's line, and the two ends
/// of a selection, which is every line a frame asks about by column.
const CACHE = 4;

/// A `Rope`, a cursor over it in grapheme clusters, and an undo stack.
///
/// This is what an editor holds and what `TextArea` is a form-shaped view of.
/// A column here is a **cluster index** and never a character or a codepoint:
/// backspace by codepoint takes one person off a family emoji and leaves a bare
/// accent behind an `é`, and the split is `ferrits:tui`'s own, which is the same
/// walk that draws.
export class TextBuffer {
  #rope: Rope;
  #row: number;
  #col: number;
  #anchorRow: number;
  #anchorCol: number;
  /// The column an up or down arrow aims for, kept across short lines so that
  /// walking down through one and out the other side lands where it started.
  #wanted: number;
  #undo: UndoStack;
  /// Bumped by every change, so a cached cluster split can tell whether the
  /// line it split is still the line that is there.
  #version: number;
  #cacheRow: number[];
  #cacheVersion: number[];
  #cacheCells: string[][];
  #cacheNext: number;
  /// The lowest row changed since anything last looked, or -1 for none.
  ///
  /// A highlighter's line states are right above an edit and unknown below it,
  /// and this is the only thing that knows which row that was. Without it the
  /// only safe answer is "from the top", which is a scan of everything above
  /// the window on every keystroke.
  #dirty: number;

  constructor(text: string) {
    this.#rope = new Rope(text);
    this.#row = 0;
    this.#col = 0;
    this.#anchorRow = -1;
    this.#anchorCol = -1;
    this.#wanted = 0;
    this.#undo = new UndoStack();
    this.#version = 0;
    this.#cacheRow = [];
    this.#cacheVersion = [];
    this.#cacheCells = [];
    this.#cacheNext = 0;
    this.#dirty = 0;
    for (let i = 0; i < CACHE; i++) {
      this.#cacheRow.push(-1);
      this.#cacheVersion.push(-1);
      this.#cacheCells.push([]);
    }
  }

  get rope(): Rope {
    return this.#rope;
  }
  get undo(): UndoStack {
    return this.#undo;
  }
  get version(): number {
    return this.#version;
  }

  /// The lowest row changed since `clearDirty`, or -1 where nothing has been.
  get dirtyFrom(): number {
    return this.#dirty;
  }

  /// Everything that watches this buffer has caught up. Called once a frame by
  /// whoever owns the buffer, and not by a view: two windows on one document
  /// both have to see the same answer before it is thrown away.
  clearDirty(): void {
    this.#dirty = -1;
  }

  #touch(row: number): void {
    if (this.#dirty < 0 || row < this.#dirty) this.#dirty = row;
  }
  get rows(): number {
    return this.#rope.lines;
  }
  get row(): number {
    return this.#row;
  }
  get column(): number {
    return this.#col;
  }
  get wanted(): number {
    return this.#wanted;
  }

  line(i: number): string {
    return this.#rope.line(i);
  }
  slice(from: number, to: number): string[] {
    return this.#rope.slice(from, to);
  }

  get value(): string {
    return this.#rope.text;
  }
  set value(next: string) {
    this.#rope = new Rope(next);
    this.#version++;
    this.#dirty = 0;
    this.#row = Math.min(this.#row, this.rows - 1);
    this.#col = Math.min(this.#col, this.columns(this.#row));
    this.#anchorRow = -1;
    this.#undo.clear();
  }

  /// The clusters of a line, split once and remembered.
  ///
  /// Four rows deep, which is what a frame asks for: the cursor's line and the
  /// two ends of a selection. Anything further down the screen is drawn as a
  /// string and never needs to know where its clusters are.
  cells(row: number): string[] {
    for (let i = 0; i < CACHE; i++) {
      if (this.#cacheRow[i] === row && this.#cacheVersion[i] === this.#version) {
        return this.#cacheCells[i]!;
      }
    }
    const parts = graphemes(this.#rope.line(row));
    const at = this.#cacheNext;
    this.#cacheRow[at] = row;
    this.#cacheVersion[at] = this.#version;
    this.#cacheCells[at] = parts;
    this.#cacheNext = (at + 1) % CACHE;
    return parts;
  }

  /// How many clusters a line has, which is where its end is.
  columns(row: number): number {
    return this.cells(row).length;
  }

  /// The screen column a cluster index sits at, which is not the index: a CJK
  /// glyph is two columns and a combining mark is none.
  columnOf(row: number, col: number): number {
    const parts = this.cells(row);
    let w = 0;
    for (let i = 0; i < col && i < parts.length; i++) w += widthOf(parts[i]!);
    return w;
  }

  /// The cluster index a screen column falls in, which is what a click means.
  indexOf(row: number, column: number): number {
    const parts = this.cells(row);
    let w = 0;
    for (let i = 0; i < parts.length; i++) {
      const n = widthOf(parts[i]!);
      if (w + n > column) return i;
      w += n;
    }
    return parts.length;
  }

  /// The text of a line up to a cluster index, which is what a renderer draws
  /// when it has to stop in the middle of one.
  head(row: number, col: number): string {
    return this.cells(row).slice(0, col).join("");
  }
  tail(row: number, col: number): string {
    return this.cells(row).slice(col).join("");
  }

  // ------------------------------------------------------- moving about

  #mark(extend: boolean): void {
    if (extend) {
      if (this.#anchorRow < 0) {
        this.#anchorRow = this.#row;
        this.#anchorCol = this.#col;
      }
    } else {
      this.#anchorRow = -1;
    }
  }

  moveTo(row: number, col: number, extend: boolean): void {
    this.#mark(extend);
    this.#row = Math.max(0, Math.min(this.rows - 1, row));
    this.#col = Math.max(0, Math.min(this.columns(this.#row), col));
    this.#wanted = this.#col;
  }

  /// Left and right, over the line ends, which is what makes a document one
  /// stream rather than a stack of independent lines.
  moveBy(by: number, extend: boolean): void {
    this.#mark(extend);
    let r = this.#row;
    let c = this.#col + by;
    while (c < 0 && r > 0) {
      r--;
      c += this.columns(r) + 1;
    }
    while (c > this.columns(r) && r + 1 < this.rows) {
      c -= this.columns(r) + 1;
      r++;
    }
    this.#row = r;
    this.#col = Math.max(0, Math.min(this.columns(r), c));
    this.#wanted = this.#col;
  }

  /// Up and down, keeping the column it was aiming for.
  moveLine(by: number, extend: boolean): void {
    this.#mark(extend);
    const want = this.#wanted;
    this.#row = Math.max(0, Math.min(this.rows - 1, this.#row + by));
    this.#col = Math.min(want, this.columns(this.#row));
    this.#wanted = want;
  }

  home(extend: boolean): void {
    this.#mark(extend);
    this.#col = 0;
    this.#wanted = 0;
  }

  end(extend: boolean): void {
    this.#mark(extend);
    this.#col = this.columns(this.#row);
    this.#wanted = this.#col;
  }

  top(extend: boolean): void {
    this.moveTo(0, 0, extend);
  }

  bottom(extend: boolean): void {
    this.moveTo(this.rows - 1, this.columns(this.rows - 1), extend);
  }

  // ------------------------------------------------------------ selection

  get hasSelection(): boolean {
    return (
      this.#anchorRow >= 0 && (this.#anchorRow !== this.#row || this.#anchorCol !== this.#col)
    );
  }
  get anchorRow(): number {
    return this.#anchorRow;
  }
  get anchorCol(): number {
    return this.#anchorCol;
  }

  /// The selection as `[startRow, startCol, endRow, endCol]`, in document
  /// order whichever way round it was made.
  get range(): number[] {
    if (this.#anchorRow < 0) return [this.#row, this.#col, this.#row, this.#col];
    const ar = this.#anchorRow;
    const ac = this.#anchorCol;
    if (ar < this.#row || (ar === this.#row && ac <= this.#col)) {
      return [ar, ac, this.#row, this.#col];
    }
    return [this.#row, this.#col, ar, ac];
  }

  selectAll(): void {
    this.#anchorRow = 0;
    this.#anchorCol = 0;
    this.#row = this.rows - 1;
    this.#col = this.columns(this.#row);
  }

  clearSelection(): void {
    this.#anchorRow = -1;
  }

  /// A selection with both ends put where the caller says, which is what a
  /// visual mode and a mouse drag both want.
  select(fromRow: number, fromCol: number, toRow: number, toCol: number): void {
    this.#anchorRow = Math.max(0, Math.min(this.rows - 1, fromRow));
    this.#anchorCol = Math.max(0, Math.min(this.columns(this.#anchorRow), fromCol));
    this.#row = Math.max(0, Math.min(this.rows - 1, toRow));
    this.#col = Math.max(0, Math.min(this.columns(this.#row), toCol));
    this.#wanted = this.#col;
  }

  get selection(): string {
    const at = this.range;
    return this.textIn(at[0]!, at[1]!, at[2]!, at[3]!);
  }

  /// The text between two positions.
  textIn(r0: number, c0: number, r1: number, c1: number): string {
    if (r0 === r1) return this.cells(r0).slice(c0, c1).join("");
    const out: string[] = [this.tail(r0, c0)];
    const middle = this.#rope.slice(r0 + 1, r1);
    for (let i = 0; i < middle.length; i++) out.push(middle[i]!);
    out.push(this.head(r1, c1));
    return out.join("\n");
  }

  // -------------------------------------------------------- changing it

  /// The one place the document changes.
  ///
  /// Everything else here is written in terms of it, so there is one place that
  /// records an undo entry, one place that bumps the version and one place that
  /// knows how a replacement moves the cursor.
  replace(r0: number, c0: number, r1: number, c1: number, text: string): void {
    const removed = this.textIn(r0, c0, r1, c1);
    const before = this.head(r0, c0);
    const after = this.tail(r1, c1);
    const parts = text.split("\n");
    const built: string[] = [];
    if (parts.length === 1) {
      built.push(before + parts[0]! + after);
    } else {
      built.push(before + parts[0]!);
      for (let i = 1; i < parts.length - 1; i++) built.push(parts[i]!);
      built.push(parts[parts.length - 1]! + after);
    }
    // One line replaced by one line is the common case and does not have to
    // change the tree's shape at all.
    if (built.length === 1 && r0 === r1) this.#rope.setLine(r0, built[0]!);
    else this.#rope.replace(r0, r1 + 1, built);
    this.#version++;
    this.#touch(r0);
    this.#undo.record(new Edit(r0, c0, removed, text, this.#row, this.#col));
    this.#anchorRow = -1;
    if (parts.length === 1) {
      this.#row = r0;
      this.#col = c0 + countCells(parts[0]!);
    } else {
      this.#row = r0 + parts.length - 1;
      this.#col = countCells(parts[parts.length - 1]!);
    }
    this.#wanted = this.#col;
  }

  deleteSelection(): boolean {
    if (!this.hasSelection) return false;
    const at = this.range;
    this.replace(at[0]!, at[1]!, at[2]!, at[3]!, "");
    return true;
  }

  insert(text: string): void {
    this.#undo.begin();
    if (this.hasSelection) {
      const at = this.range;
      this.replace(at[0]!, at[1]!, at[2]!, at[3]!, text);
    } else {
      this.replace(this.#row, this.#col, this.#row, this.#col, text);
    }
    this.#undo.commit();
  }

  newline(): void {
    this.insert("\n");
  }

  backspace(): void {
    if (this.deleteSelection()) return;
    if (this.#col > 0) {
      this.replace(this.#row, this.#col - 1, this.#row, this.#col, "");
      return;
    }
    if (this.#row === 0) return;
    const above = this.columns(this.#row - 1);
    this.replace(this.#row - 1, above, this.#row, 0, "");
  }

  deleteForward(): void {
    if (this.deleteSelection()) return;
    if (this.#col < this.columns(this.#row)) {
      this.replace(this.#row, this.#col, this.#row, this.#col + 1, "");
      return;
    }
    if (this.#row + 1 >= this.rows) return;
    this.replace(this.#row, this.#col, this.#row + 1, 0, "");
  }

  /// Whole lines out of the document, which is what `dd` is and what a form's
  /// ctrl-d is. Answers them, with the newline that ended the last, so that a
  /// register holding the result pastes back as lines.
  deleteLines(from: number, to: number): string {
    const first = Math.max(0, from);
    const last = Math.min(this.rows - 1, to);
    // Read before the replacement, which moves the cursor to the join it made.
    const want = this.#col;
    const text = this.#rope.slice(first, last + 1).join("\n") + "\n";
    if (last + 1 >= this.rows) {
      // The last line of the document has no newline after it to take, so what
      // goes is the one before it instead, and an empty document is one line.
      if (first === 0) this.replace(0, 0, last, this.columns(last), "");
      else this.replace(first - 1, this.columns(first - 1), last, this.columns(last), "");
    } else {
      this.replace(first, 0, last + 1, 0, "");
    }
    this.#row = Math.min(first, this.rows - 1);
    this.#col = Math.min(want, this.columns(this.#row));
    this.#wanted = this.#col;
    return text;
  }

  deleteLine(): void {
    this.#undo.begin();
    this.deleteLines(this.#row, this.#row);
    this.#undo.commit();
  }

  cut(): string {
    const s = this.selection;
    this.#undo.begin();
    this.deleteSelection();
    this.#undo.commit();
    return s;
  }

  copy(): string {
    return this.selection;
  }

  paste(text: string): void {
    this.insert(text);
  }

  // ------------------------------------------------------------ history

  /// The last step, taken back. Answers whether there was one.
  undoStep(): boolean {
    const group = this.#undo.popUndo();
    if (group === undefined) return false;
    const redo: Edit[] = [];
    for (let i = group.length - 1; i >= 0; i--) {
      const e = group[i]!;
      const end = advance(e.row, e.col, e.inserted);
      this.#applySilently(e.row, e.col, end[0]!, end[1]!, e.removed);
      redo.push(e);
    }
    this.#undo.pushRedo(redo);
    const first = group[0]!;
    this.moveTo(first.fromRow, first.fromCol, false);
    return true;
  }

  redoStep(): boolean {
    const group = this.#undo.popRedo();
    if (group === undefined) return false;
    const done: Edit[] = [];
    for (let i = group.length - 1; i >= 0; i--) {
      const e = group[i]!;
      const end = advance(e.row, e.col, e.removed);
      this.#applySilently(e.row, e.col, end[0]!, end[1]!, e.inserted);
      done.push(e);
    }
    this.#undo.pushDone(done);
    return true;
  }

  /// A replacement that does not record one, because replaying history must not
  /// become history: an undo that pushed an undo entry could never finish.
  #applySilently(r0: number, c0: number, r1: number, c1: number, text: string): void {
    const before = this.head(r0, c0);
    const after = this.tail(Math.min(r1, this.rows - 1), c1);
    const parts = text.split("\n");
    const built: string[] = [];
    if (parts.length === 1) {
      built.push(before + parts[0]! + after);
    } else {
      built.push(before + parts[0]!);
      for (let i = 1; i < parts.length - 1; i++) built.push(parts[i]!);
      built.push(parts[parts.length - 1]! + after);
    }
    const end = Math.min(r1, this.rows - 1);
    if (built.length === 1 && r0 === end) this.#rope.setLine(r0, built[0]!);
    else this.#rope.replace(r0, end + 1, built);
    this.#version++;
    this.#touch(r0);
    this.#anchorRow = -1;
    if (parts.length === 1) {
      this.#row = r0;
      this.#col = c0 + countCells(parts[0]!);
    } else {
      this.#row = r0 + parts.length - 1;
      this.#col = countCells(parts[parts.length - 1]!);
    }
    this.#wanted = this.#col;
  }
}

/// How many clusters a string is.
export function countCells(s: string): number {
  return s === "" ? 0 : graphemes(s).length;
}

/// Where a position ends up after a piece of text is written at it.
export function advance(row: number, col: number, text: string): number[] {
  const nl = text.indexOf("\n");
  if (nl < 0) return [row, col + countCells(text)];
  const parts = text.split("\n");
  return [row + parts.length - 1, countCells(parts[parts.length - 1]!)];
}

// ------------------------------------------------------------------- view

/// One window onto a document: where its cursor is, and how far it has
/// scrolled.
///
/// **The document holds a cursor and this holds a remembered one.** Two
/// windows on one file cannot both be the place an edit happens, so there is
/// one cursor that edits happen at -- the buffer's -- and `focus` is what makes
/// it this view's. That is vim's own model, where the buffer is the text and
/// the window is where you are looking at it, and it is why an edit in one
/// window does not move the cursor in the other.
///
/// A remembered position can be left past the end of a line, or past the end
/// of the document, by an edit made through another window. `focus` clamps
/// rather than trusting it, which is the one thing that has to be true before
/// anything reads it.
export class View {
  readonly buffer: TextBuffer;
  row: number;
  col: number;
  anchorRow: number;
  anchorCol: number;
  scrollX: number;
  scrollY: number;

  constructor(buffer: TextBuffer) {
    this.buffer = buffer;
    this.row = 0;
    this.col = 0;
    this.anchorRow = -1;
    this.anchorCol = -1;
    this.scrollX = 0;
    this.scrollY = 0;
  }

  /// This view's cursor becomes the document's, which is what a window
  /// becoming the current one means.
  focus(): void {
    const b = this.buffer;
    const row = Math.max(0, Math.min(b.rows - 1, this.row));
    const col = Math.max(0, Math.min(b.columns(row), this.col));
    if (this.anchorRow >= 0) {
      b.select(this.anchorRow, this.anchorCol, row, col);
    } else {
      b.moveTo(row, col, false);
    }
    this.row = row;
    this.col = col;
  }

  /// And back, after whatever the keystroke did.
  sync(): void {
    const b = this.buffer;
    this.row = b.row;
    this.col = b.column;
    this.anchorRow = b.anchorRow;
    this.anchorCol = b.anchorCol;
  }

  /// The scroll that keeps the cursor in an area, by the least that does.
  reveal(area: Rect): void {
    if (area.h <= 0 || area.w <= 0) return;
    const b = this.buffer;
    const row = Math.max(0, Math.min(b.rows - 1, this.row));
    if (row < this.scrollY) this.scrollY = row;
    if (row >= this.scrollY + area.h) this.scrollY = row - area.h + 1;
    const last = Math.max(0, b.rows - area.h);
    if (this.scrollY > last) this.scrollY = last;
    if (this.scrollY < 0) this.scrollY = 0;
    const col = Math.min(b.columns(row), this.col);
    if (col < this.scrollX) this.scrollX = col;
    while (b.columnOf(row, col) - b.columnOf(row, this.scrollX) >= area.w) this.scrollX++;
  }

  /// Where the terminal's own cursor belongs after this view is drawn, or -1
  /// across where it has scrolled out of sight.
  cursorAt(area: Rect): number[] {
    const b = this.buffer;
    const row = Math.max(0, Math.min(b.rows - 1, this.row));
    const y = row - this.scrollY;
    if (y < 0 || y >= area.h) return [-1, -1];
    const col = Math.min(b.columns(row), this.col);
    const x = b.columnOf(row, col) - b.columnOf(row, this.scrollX);
    if (x < 0 || x >= area.w) return [-1, -1];
    return [area.x + x, area.y + y];
  }

  /// Which row and column a screen position falls on, which is what a click
  /// in this window means.
  positionAt(area: Rect, x: number, y: number): number[] {
    const b = this.buffer;
    const row = Math.max(0, Math.min(b.rows - 1, y - area.y + this.scrollY));
    return [row, b.indexOf(row, x - area.x + b.columnOf(row, this.scrollX))];
  }

  /// The rows on screen, which is what a renderer walks.
  lines(area: Rect): string[] {
    return this.buffer.slice(this.scrollY, Math.min(this.buffer.rows, this.scrollY + area.h));
  }

  scrollBy(rows: number, area: Rect): void {
    const last = Math.max(0, this.buffer.rows - area.h);
    this.scrollY = Math.max(0, Math.min(last, this.scrollY + rows));
    // The cursor follows the window rather than staying where it was, which is
    // what a wheel over a pane does and what `ctrl-e` does not.
    this.row = Math.max(this.scrollY, Math.min(this.scrollY + area.h - 1, this.row));
  }
}
