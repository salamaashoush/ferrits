// The controls a form is made of.
//
// **Nothing here reads an event.** Every control takes one through `onKey` or
// `onMouse`, which are methods a program calls, and answers whether it used it.
// The bindings inside them are a default and not a rule: every one of them is
// a public method beside it, so a program that wants `ctrl-w` to delete a word
// and nothing else calls `deleteWordLeft()` itself and never calls `onKey` at
// all. That is the ratatui side of the trade -- you own the loop -- with the
// tedious part written down rather than left out.
//
// Text is held as **grapheme clusters** and not as characters or codepoints,
// because that is what a cursor moves over: backspace by codepoint takes one
// person off a family emoji and leaves a bare accent behind an `é`. The split
// is `tsllvm:tui`'s own, which is the same walk that draws, so what a field
// deletes is exactly what it drew.
import { graphemes, widthOf } from "tsllvm:tui";
import { Rect } from "./geometry.ts";
import { Align, Color, Line, Span, Style } from "./style.ts";
import { Surface } from "./surface.ts";
import { Event } from "./surface.ts";

function cells(s: string): string[] {
  return graphemes(s);
}

function widthOfAll(parts: string[], from: number, to: number): number {
  let w = 0;
  for (let i = from; i < to && i < parts.length; i++) w += widthOf(parts[i]!);
  return w;
}

const WORD_BREAK = " \t.,;:!?/\\()[]{}<>\"'`|&";

/// One line of editable text, with a cursor and a selection.
export class Input {
  #parts: string[];
  #cursor: number;
  /// Where a selection started, or -1 for none. The cursor is its other end,
  /// so a selection has a direction and shift-left from the middle of one
  /// shrinks it rather than starting a new one.
  #anchor: number;
  #scroll: number;

  placeholder: string;
  /// Draw every cluster as `mask` instead of itself. The value is untouched;
  /// what a password field hides is the drawing and not the string.
  mask: string;
  style: Style;
  selectionStyle: Style;
  placeholderStyle: Style;
  cursorStyle: Style;

  constructor(value: string) {
    this.#parts = cells(value);
    this.#cursor = this.#parts.length;
    this.#anchor = -1;
    this.#scroll = 0;
    this.placeholder = "";
    this.mask = "";
    this.style = Style.none();
    this.selectionStyle = Style.fore(Color.black).on(Color.cyan);
    this.placeholderStyle = Style.fore(Color.darkGrey);
    this.cursorStyle = Style.none().reverse();
  }

  get value(): string {
    return this.#parts.join("");
  }
  set value(next: string) {
    this.#parts = cells(next);
    if (this.#cursor > this.#parts.length) this.#cursor = this.#parts.length;
    this.#anchor = -1;
  }

  /// How many grapheme clusters, which is what the cursor counts in. Not
  /// `length`: the characters, the codepoints and the columns are all
  /// different numbers here and none of them is the obvious one.
  get count(): number {
    return this.#parts.length;
  }

  /// The columns it would take to draw, which is a third number again.
  get width(): number {
    return widthOfAll(this.#parts, 0, this.#parts.length);
  }
  get cursor(): number {
    return this.#cursor;
  }
  get anchor(): number {
    return this.#anchor;
  }
  get hasSelection(): boolean {
    return this.#anchor >= 0 && this.#anchor !== this.#cursor;
  }
  get selectionStart(): number {
    return Math.min(this.#anchor < 0 ? this.#cursor : this.#anchor, this.#cursor);
  }
  get selectionEnd(): number {
    return Math.max(this.#anchor < 0 ? this.#cursor : this.#anchor, this.#cursor);
  }
  get selection(): string {
    return this.#parts.slice(this.selectionStart, this.selectionEnd).join("");
  }

  // ------------------------------------------------------- moving about

  /// `extend` keeps the anchor where it is, which is what holding shift does.
  moveTo(at: number, extend: boolean): void {
    const to = Math.max(0, Math.min(this.#parts.length, at));
    if (extend) {
      if (this.#anchor < 0) this.#anchor = this.#cursor;
    } else {
      this.#anchor = -1;
    }
    this.#cursor = to;
  }

  moveBy(by: number, extend: boolean): void {
    // Without shift, an arrow out of a selection lands on its edge rather than
    // one past the cursor, which is what every editor does.
    if (!extend && this.hasSelection) {
      const to = by < 0 ? this.selectionStart : this.selectionEnd;
      this.#anchor = -1;
      this.#cursor = to;
      return;
    }
    this.moveTo(this.#cursor + by, extend);
  }

  home(extend: boolean): void {
    this.moveTo(0, extend);
  }
  end(extend: boolean): void {
    this.moveTo(this.#parts.length, extend);
  }

  /// The start of the word to the left, skipping the run of breaks first so
  /// that a cursor sitting after a space lands on the word before it.
  wordLeft(extend: boolean): void {
    let i = this.#cursor;
    while (i > 0 && WORD_BREAK.includes(this.#parts[i - 1]!)) i--;
    while (i > 0 && !WORD_BREAK.includes(this.#parts[i - 1]!)) i--;
    this.moveTo(i, extend);
  }

  wordRight(extend: boolean): void {
    const n = this.#parts.length;
    let i = this.#cursor;
    while (i < n && WORD_BREAK.includes(this.#parts[i]!)) i++;
    while (i < n && !WORD_BREAK.includes(this.#parts[i]!)) i++;
    this.moveTo(i, extend);
  }

  selectAll(): void {
    this.#anchor = 0;
    this.#cursor = this.#parts.length;
  }
  clearSelection(): void {
    this.#anchor = -1;
  }

  // -------------------------------------------------------- changing it

  /// Whatever is selected, gone, and the cursor where it was. Answers whether
  /// there was any, so `insert` can use it and so can `delete`.
  deleteSelection(): boolean {
    if (!this.hasSelection) return false;
    const from = this.selectionStart;
    const to = this.selectionEnd;
    this.#parts = this.#parts.slice(0, from).concat(this.#parts.slice(to));
    this.#cursor = from;
    this.#anchor = -1;
    return true;
  }

  insert(text: string): void {
    this.deleteSelection();
    const add = cells(text);
    this.#parts = this.#parts
      .slice(0, this.#cursor)
      .concat(add)
      .concat(this.#parts.slice(this.#cursor));
    this.#cursor += add.length;
  }

  backspace(): void {
    if (this.deleteSelection()) return;
    if (this.#cursor === 0) return;
    this.#parts = this.#parts
      .slice(0, this.#cursor - 1)
      .concat(this.#parts.slice(this.#cursor));
    this.#cursor--;
  }

  deleteForward(): void {
    if (this.deleteSelection()) return;
    if (this.#cursor >= this.#parts.length) return;
    this.#parts = this.#parts
      .slice(0, this.#cursor)
      .concat(this.#parts.slice(this.#cursor + 1));
  }

  deleteWordLeft(): void {
    if (this.deleteSelection()) return;
    const to = this.#cursor;
    this.wordLeft(false);
    this.#parts = this.#parts.slice(0, this.#cursor).concat(this.#parts.slice(to));
  }

  deleteToEnd(): void {
    if (this.deleteSelection()) return;
    this.#parts = this.#parts.slice(0, this.#cursor);
  }

  deleteToStart(): void {
    if (this.deleteSelection()) return;
    this.#parts = this.#parts.slice(this.#cursor);
    this.#cursor = 0;
  }

  clear(): void {
    this.#parts = [];
    this.#cursor = 0;
    this.#anchor = -1;
  }

  /// The selection, removed and answered. There is no system clipboard here:
  /// a terminal program has no portable way to reach one, and what a program
  /// does with the text is its own business.
  cut(): string {
    const s = this.selection;
    this.deleteSelection();
    return s;
  }
  copy(): string {
    return this.selection;
  }
  paste(text: string): void {
    this.insert(text);
  }

  // ------------------------------------------------------------ events

  /// The default bindings, as one method a program calls or does not.
  ///
  /// Answers whether the event was used, so a caller can fall through to its
  /// own handling for everything this left alone. Every branch below is a
  /// public method, so a program that wants different keys calls those.
  onKey(e: Event): boolean {
    if (!e.isKey) return false;
    // Navigation matches the key's **name** and reads the modifiers beside it,
    // rather than matching `binding`. A shift-arrow's binding is "shift-left",
    // which is the right thing for a chord and the wrong thing here: holding
    // shift is what extends a selection, not a different key.
    const k = e.name;
    const b = e.binding;
    const shift = e.shift;
    const word = e.ctrl || e.alt;
    if (k === "left") {
      if (word) this.wordLeft(shift);
      else this.moveBy(-1, shift);
      return true;
    }
    if (k === "right") {
      if (word) this.wordRight(shift);
      else this.moveBy(1, shift);
      return true;
    }
    if (k === "home" || b === "ctrl-a") {
      this.home(shift);
      return true;
    }
    if (k === "end" || b === "ctrl-e") {
      this.end(shift);
      return true;
    }
    if (k === "backspace") {
      if (word) this.deleteWordLeft();
      else this.backspace();
      return true;
    }
    if (k === "delete") {
      this.deleteForward();
      return true;
    }
    if (b === "ctrl-w") {
      this.deleteWordLeft();
      return true;
    }
    if (b === "ctrl-k") {
      this.deleteToEnd();
      return true;
    }
    if (b === "ctrl-u") {
      this.deleteToStart();
      return true;
    }
    if (k === "space") {
      this.insert(" ");
      return true;
    }
    // A printable key is whatever the terminal decoded to a character, which
    // is one grapheme by construction: anything else is a named key.
    if (e.ch !== "" && !e.ctrl && !e.alt) {
      this.insert(e.ch);
      return true;
    }
    return false;
  }

  /// A press puts the cursor where it was clicked; a drag extends from there.
  /// `area` is what the last frame drew into.
  onMouse(e: Event, area: Rect): boolean {
    if (!e.isMouse || !area.contains(e.x, e.y)) return false;
    if (!e.isPress && !e.isDrag) return false;
    const at = this.indexAt(area, e.x);
    this.moveTo(at, e.isDrag);
    return true;
  }

  /// Which cluster a column is over, which is what a click means.
  indexAt(area: Rect, x: number): number {
    let col = x - area.x;
    let i = this.#scroll;
    while (i < this.#parts.length) {
      const w = widthOf(this.#parts[i]!);
      if (col < w) break;
      col -= w;
      i++;
    }
    return i;
  }

  // ----------------------------------------------------------- drawing

  /// Where the terminal's own cursor should sit after this frame, so a program
  /// can call `terminal.cursor(...)` with it. Answers -1 across where the
  /// cursor has scrolled out of view.
  cursorAt(area: Rect): number[] {
    this.#reveal(area.w);
    const col = widthOfAll(this.#parts, this.#scroll, this.#cursor);
    if (col > area.w) return [-1, -1];
    return [area.x + col, area.y];
  }

  /// The scroll that keeps the cursor on screen, by the least that does.
  #reveal(width: number): void {
    if (width <= 0) return;
    if (this.#cursor < this.#scroll) this.#scroll = this.#cursor;
    // Walk back from the cursor until the run fits, which is what keeps a
    // wide glyph from being half off the edge.
    while (widthOfAll(this.#parts, this.#scroll, this.#cursor) >= width) {
      this.#scroll++;
    }
  }

  render(s: Surface): void {
    const area = s.area;
    if (area.empty) return;
    this.#reveal(area.w);

    if (this.#parts.length === 0 && this.placeholder !== "") {
      s.text(0, 0, this.placeholder, this.placeholderStyle);
      return;
    }

    const from = this.selectionStart;
    const to = this.selectionEnd;
    let x = 0;
    for (let i = this.#scroll; i < this.#parts.length && x < area.w; i++) {
      const glyph = this.mask === "" ? this.#parts[i]! : this.mask;
      const inSelection = this.hasSelection && i >= from && i < to;
      const onCursor = !this.hasSelection && i === this.#cursor;
      const style = inSelection
        ? this.selectionStyle
        : onCursor
          ? this.cursorStyle
          : this.style;
      s.cell(x, 0, glyph, style);
      x += widthOf(glyph);
    }
    // A cursor past the last character has no cell of its own to invert, so it
    // is drawn as a blank one.
    if (!this.hasSelection && this.#cursor >= this.#parts.length && x < area.w) {
      s.cell(x, 0, " ", this.cursorStyle);
    }
  }
}

/// A labelled on-or-off.
export class Checkbox {
  label: string;
  checked: boolean;
  style: Style;
  checkedStyle: Style;
  /// The three cells drawn before the label. Two shapes so that a terminal
  /// without the box-drawing glyphs still reads.
  marks: string[];

  constructor(label: string, checked: boolean) {
    this.label = label;
    this.checked = checked;
    this.style = Style.none();
    this.checkedStyle = Style.fore(Color.green);
    this.marks = ["[ ] ", "[x] "];
  }

  toggle(): void {
    this.checked = !this.checked;
  }

  /// Space and enter toggle. Anything else is the caller's.
  onKey(e: Event): boolean {
    if (!e.isKey) return false;
    if (e.name === "space" || e.name === "enter") {
      this.toggle();
      return true;
    }
    return false;
  }

  onMouse(e: Event, area: Rect): boolean {
    if (!e.isMouse || !e.isPress || !area.contains(e.x, e.y)) return false;
    this.toggle();
    return true;
  }

  render(s: Surface): void {
    const mark = this.marks[this.checked ? 1 : 0]!;
    const style = this.checked ? this.checkedStyle : this.style;
    const w = s.text(0, 0, mark, style);
    s.text(w, 0, this.label, this.style);
  }
}

/// One of several, which is what a radio group is.
export class RadioGroup {
  options: string[];
  selected: number;
  style: Style;
  selectedStyle: Style;
  marks: string[];
  /// Down the screen rather than across it.
  vertical: boolean;

  constructor(options: string[], selected: number) {
    this.options = options;
    this.selected = selected;
    this.style = Style.none();
    this.selectedStyle = Style.fore(Color.cyan);
    this.marks = ["( ) ", "(o) "];
    this.vertical = true;
  }

  select(i: number): void {
    if (i >= 0 && i < this.options.length) this.selected = i;
  }
  move(by: number): void {
    const n = this.options.length;
    if (n === 0) return;
    this.selected = (this.selected + by + n) % n;
  }

  onKey(e: Event): boolean {
    if (!e.isKey) return false;
    const b = e.name;
    const back = this.vertical ? "up" : "left";
    const on = this.vertical ? "down" : "right";
    if (b === back) {
      this.move(-1);
      return true;
    }
    if (b === on) {
      this.move(1);
      return true;
    }
    return false;
  }

  /// Which option a position is over, or -1.
  indexAt(area: Rect, x: number, y: number): number {
    if (!area.contains(x, y)) return -1;
    if (this.vertical) {
      const i = y - area.y;
      return i < this.options.length ? i : -1;
    }
    let at = x - area.x;
    for (let i = 0; i < this.options.length; i++) {
      const w = widthOf(this.marks[0]! + this.options[i]! + " ");
      if (at < w) return i;
      at -= w;
    }
    return -1;
  }

  onMouse(e: Event, area: Rect): boolean {
    if (!e.isMouse || !e.isPress) return false;
    const i = this.indexAt(area, e.x, e.y);
    if (i < 0) return false;
    this.selected = i;
    return true;
  }

  render(s: Surface): void {
    let x = 0;
    for (let i = 0; i < this.options.length; i++) {
      const on = i === this.selected;
      const mark = this.marks[on ? 1 : 0]!;
      const style = on ? this.selectedStyle : this.style;
      if (this.vertical) {
        if (i >= s.area.h) break;
        const w = s.text(0, i, mark, style);
        s.text(w, i, this.options[i]!, this.style);
      } else {
        x += s.text(x, 0, mark, style);
        x += s.text(x, 0, this.options[i]! + " ", this.style);
      }
    }
  }
}

/// Several lines of editable text, with a cursor, a selection and its own
/// scroll.
///
/// The lines are grapheme clusters like `Input`'s, one array each, because a
/// single flat string would make every edit a split and a join of the whole
/// document. A cursor is a line and an offset into it, and a selection is two
/// of those.
export class TextArea {
  #lines: string[][];
  #row: number;
  #col: number;
  /// The other end of the selection, as a row and a column, or -1 for none.
  #anchorRow: number;
  #anchorCol: number;
  #scrollY: number;
  #scrollX: number;
  /// The column an up or down arrow tries to land on, remembered across short
  /// lines: walking down through a short line and out the other side puts the
  /// cursor back where it was, which is what every editor does and what
  /// recomputing it from the current column would lose.
  #wanted: number;

  style: Style;
  selectionStyle: Style;
  cursorStyle: Style;
  placeholder: string;
  placeholderStyle: Style;
  /// Whether tab inserts a tab or is left for the caller, which is where focus
  /// usually wants it.
  tabInserts: boolean;
  tabWidth: number;

  constructor(text: string) {
    this.#lines = [];
    for (const line of text.split("\n")) this.#lines.push(cells(line));
    if (this.#lines.length === 0) this.#lines.push([]);
    this.#row = 0;
    this.#col = 0;
    this.#anchorRow = -1;
    this.#anchorCol = -1;
    this.#scrollY = 0;
    this.#scrollX = 0;
    this.#wanted = 0;
    this.style = Style.none();
    this.selectionStyle = Style.fore(Color.black).on(Color.cyan);
    this.cursorStyle = Style.none().reverse();
    this.placeholder = "";
    this.placeholderStyle = Style.fore(Color.darkGrey);
    this.tabInserts = false;
    this.tabWidth = 2;
  }

  get value(): string {
    const out: string[] = [];
    for (const line of this.#lines) out.push(line.join(""));
    return out.join("\n");
  }
  set value(next: string) {
    this.#lines = [];
    for (const line of next.split("\n")) this.#lines.push(cells(line));
    if (this.#lines.length === 0) this.#lines.push([]);
    this.#row = Math.min(this.#row, this.#lines.length - 1);
    this.#col = Math.min(this.#col, this.#lines[this.#row]!.length);
    this.#anchorRow = -1;
  }

  get rows(): number {
    return this.#lines.length;
  }
  get row(): number {
    return this.#row;
  }
  get column(): number {
    return this.#col;
  }
  line(i: number): string {
    return (this.#lines[i] ?? []).join("");
  }

  get hasSelection(): boolean {
    return this.#anchorRow >= 0 && (this.#anchorRow !== this.#row || this.#anchorCol !== this.#col);
  }

  /// The selection as `[startRow, startCol, endRow, endCol]`, in document
  /// order whichever way round it was made.
  get range(): number[] {
    if (!this.hasSelection) return [this.#row, this.#col, this.#row, this.#col];
    const a = [this.#anchorRow, this.#anchorCol];
    const b = [this.#row, this.#col];
    const first = a[0]! < b[0]! || (a[0] === b[0] && a[1]! <= b[1]!) ? a : b;
    const last = first === a ? b : a;
    return [first[0]!, first[1]!, last[0]!, last[1]!];
  }

  get selection(): string {
    if (!this.hasSelection) return "";
    const at = this.range;
    const r0 = at[0]!;
    const c0 = at[1]!;
    const r1 = at[2]!;
    const c1 = at[3]!;
    if (r0 === r1) return this.#lines[r0]!.slice(c0, c1).join("");
    const out: string[] = [this.#lines[r0]!.slice(c0).join("")];
    for (let r = r0 + 1; r < r1; r++) out.push(this.#lines[r]!.join(""));
    out.push(this.#lines[r1]!.slice(0, c1).join(""));
    return out.join("\n");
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
    this.#row = Math.max(0, Math.min(this.#lines.length - 1, row));
    this.#col = Math.max(0, Math.min(this.#lines[this.#row]!.length, col));
    this.#wanted = this.#col;
  }

  /// Left and right, wrapping over the line ends, which is what makes a
  /// document one stream rather than a stack of independent lines.
  moveBy(by: number, extend: boolean): void {
    this.#mark(extend);
    let r = this.#row;
    let c = this.#col + by;
    while (c < 0 && r > 0) {
      r--;
      c += this.#lines[r]!.length + 1;
    }
    while (c > this.#lines[r]!.length && r + 1 < this.#lines.length) {
      c -= this.#lines[r]!.length + 1;
      r++;
    }
    this.#row = r;
    this.#col = Math.max(0, Math.min(this.#lines[r]!.length, c));
    this.#wanted = this.#col;
  }

  /// Up and down, keeping the column it was aiming for.
  moveLine(by: number, extend: boolean): void {
    this.#mark(extend);
    const want = this.#wanted;
    this.#row = Math.max(0, Math.min(this.#lines.length - 1, this.#row + by));
    this.#col = Math.min(want, this.#lines[this.#row]!.length);
    this.#wanted = want;
  }

  home(extend: boolean): void {
    this.#mark(extend);
    this.#col = 0;
    this.#wanted = 0;
  }
  end(extend: boolean): void {
    this.#mark(extend);
    this.#col = this.#lines[this.#row]!.length;
    this.#wanted = this.#col;
  }
  top(extend: boolean): void {
    this.moveTo(0, 0, extend);
  }
  bottom(extend: boolean): void {
    this.moveTo(this.#lines.length - 1, this.#lines[this.#lines.length - 1]!.length, extend);
  }
  selectAll(): void {
    this.#anchorRow = 0;
    this.#anchorCol = 0;
    this.#row = this.#lines.length - 1;
    this.#col = this.#lines[this.#row]!.length;
  }
  clearSelection(): void {
    this.#anchorRow = -1;
  }

  // -------------------------------------------------------- changing it

  deleteSelection(): boolean {
    if (!this.hasSelection) return false;
    const r0 = this.range[0]!;
    const c0 = this.range[1]!;
    const r1 = this.range[2]!;
    const c1 = this.range[3]!;
    const head = this.#lines[r0]!.slice(0, c0);
    const tail = this.#lines[r1]!.slice(c1);
    const rest: string[][] = [];
    for (let r = 0; r < r0; r++) rest.push(this.#lines[r]!);
    rest.push(head.concat(tail));
    for (let r = r1 + 1; r < this.#lines.length; r++) rest.push(this.#lines[r]!);
    this.#lines = rest;
    this.#row = r0;
    this.#col = c0;
    this.#anchorRow = -1;
    this.#wanted = c0;
    return true;
  }

  insert(text: string): void {
    this.deleteSelection();
    const parts = text.split("\n");
    const line = this.#lines[this.#row]!;
    const head = line.slice(0, this.#col);
    const tail = line.slice(this.#col);
    if (parts.length === 1) {
      const add = cells(parts[0]!);
      this.#lines[this.#row] = head.concat(add).concat(tail);
      this.#col += add.length;
      this.#wanted = this.#col;
      return;
    }
    const built: string[][] = [];
    for (let r = 0; r < this.#row; r++) built.push(this.#lines[r]!);
    built.push(head.concat(cells(parts[0]!)));
    for (let i = 1; i < parts.length - 1; i++) built.push(cells(parts[i]!));
    const last = cells(parts[parts.length - 1]!);
    built.push(last.concat(tail));
    for (let r = this.#row + 1; r < this.#lines.length; r++) built.push(this.#lines[r]!);
    this.#lines = built;
    this.#row += parts.length - 1;
    this.#col = last.length;
    this.#wanted = this.#col;
  }

  newline(): void {
    this.insert("\n");
  }

  backspace(): void {
    if (this.deleteSelection()) return;
    if (this.#col > 0) {
      const line = this.#lines[this.#row]!;
      this.#lines[this.#row] = line.slice(0, this.#col - 1).concat(line.slice(this.#col));
      this.#col--;
      this.#wanted = this.#col;
      return;
    }
    // At the front of a line, backspace joins it to the one above.
    if (this.#row === 0) return;
    const above = this.#lines[this.#row - 1]!;
    const here = this.#lines[this.#row]!;
    const at = above.length;
    const merged: string[][] = [];
    for (let r = 0; r < this.#row - 1; r++) merged.push(this.#lines[r]!);
    merged.push(above.concat(here));
    for (let r = this.#row + 1; r < this.#lines.length; r++) merged.push(this.#lines[r]!);
    this.#lines = merged;
    this.#row--;
    this.#col = at;
    this.#wanted = at;
  }

  deleteForward(): void {
    if (this.deleteSelection()) return;
    const line = this.#lines[this.#row]!;
    if (this.#col < line.length) {
      this.#lines[this.#row] = line.slice(0, this.#col).concat(line.slice(this.#col + 1));
      return;
    }
    if (this.#row + 1 >= this.#lines.length) return;
    const merged: string[][] = [];
    for (let r = 0; r < this.#row; r++) merged.push(this.#lines[r]!);
    merged.push(line.concat(this.#lines[this.#row + 1]!));
    for (let r = this.#row + 2; r < this.#lines.length; r++) merged.push(this.#lines[r]!);
    this.#lines = merged;
  }

  deleteLine(): void {
    if (this.#lines.length === 1) {
      this.#lines[0] = [];
      this.#col = 0;
      return;
    }
    const rest: string[][] = [];
    for (let r = 0; r < this.#lines.length; r++) {
      if (r !== this.#row) rest.push(this.#lines[r]!);
    }
    this.#lines = rest;
    this.#row = Math.min(this.#row, this.#lines.length - 1);
    this.#col = Math.min(this.#col, this.#lines[this.#row]!.length);
  }

  cut(): string {
    const s = this.selection;
    this.deleteSelection();
    return s;
  }
  copy(): string {
    return this.selection;
  }
  paste(text: string): void {
    this.insert(text);
  }

  // ------------------------------------------------------------ events

  onKey(e: Event): boolean {
    if (!e.isKey) return false;
    // The name and the modifiers, not `binding`; see the note on `Input.onKey`.
    const k = e.name;
    const b = e.binding;
    const shift = e.shift;
    if (k === "left") {
      this.moveBy(-1, shift);
      return true;
    }
    if (k === "right") {
      this.moveBy(1, shift);
      return true;
    }
    if (k === "up") {
      this.moveLine(-1, shift);
      return true;
    }
    if (k === "down") {
      this.moveLine(1, shift);
      return true;
    }
    if (k === "pageup") {
      this.moveLine(-10, shift);
      return true;
    }
    if (k === "pagedown") {
      this.moveLine(10, shift);
      return true;
    }
    if (k === "home" || b === "ctrl-a") {
      this.home(shift);
      return true;
    }
    if (k === "end" || b === "ctrl-e") {
      this.end(shift);
      return true;
    }
    if (k === "enter") {
      this.newline();
      return true;
    }
    if (k === "backspace") {
      this.backspace();
      return true;
    }
    if (k === "delete") {
      this.deleteForward();
      return true;
    }
    if (b === "ctrl-d") {
      this.deleteLine();
      return true;
    }
    if (k === "space") {
      this.insert(" ");
      return true;
    }
    if (k === "tab" && this.tabInserts) {
      this.insert(" ".repeat(this.tabWidth));
      return true;
    }
    if (e.ch !== "" && !e.ctrl && !e.alt) {
      this.insert(e.ch);
      return true;
    }
    return false;
  }

  /// Where a position falls in the document, as a row and a column.
  positionAt(area: Rect, x: number, y: number): number[] {
    const row = Math.max(
      0,
      Math.min(this.#lines.length - 1, y - area.y + this.#scrollY),
    );
    const line = this.#lines[row]!;
    let col = x - area.x + this.#scrollX;
    let i = 0;
    let at = 0;
    while (i < line.length) {
      const w = widthOf(line[i]!);
      if (at + w > col) break;
      at += w;
      i++;
    }
    return [row, i];
  }

  onMouse(e: Event, area: Rect): boolean {
    if (!e.isMouse || !area.contains(e.x, e.y)) return false;
    if (e.isWheel) {
      this.#scrollY = Math.max(
        0,
        Math.min(this.#lines.length - 1, this.#scrollY + e.wheel * 3),
      );
      return true;
    }
    if (!e.isPress && !e.isDrag) return false;
    const at = this.positionAt(area, e.x, e.y);
    this.moveTo(at[0]!, at[1]!, e.isDrag);
    return true;
  }

  // ----------------------------------------------------------- drawing

  /// Where the terminal's cursor should sit, or -1 across when it is off view.
  cursorAt(area: Rect): number[] {
    this.#reveal(area);
    const y = this.#row - this.#scrollY;
    if (y < 0 || y >= area.h) return [-1, -1];
    const x = widthOfAll(this.#lines[this.#row]!, this.#scrollX, this.#col);
    if (x >= area.w) return [-1, -1];
    return [area.x + x, area.y + y];
  }

  #reveal(area: Rect): void {
    if (area.h <= 0 || area.w <= 0) return;
    if (this.#row < this.#scrollY) this.#scrollY = this.#row;
    if (this.#row >= this.#scrollY + area.h) this.#scrollY = this.#row - area.h + 1;
    if (this.#col < this.#scrollX) this.#scrollX = this.#col;
    while (widthOfAll(this.#lines[this.#row]!, this.#scrollX, this.#col) >= area.w) {
      this.#scrollX++;
    }
  }

  get scrollY(): number {
    return this.#scrollY;
  }

  render(s: Surface): void {
    const area = s.area;
    if (area.empty) return;
    this.#reveal(area);

    if (this.#lines.length === 1 && this.#lines[0]!.length === 0 && this.placeholder !== "") {
      s.text(0, 0, this.placeholder, this.placeholderStyle);
      if (!this.hasSelection) s.cell(0, 0, " ", this.cursorStyle);
      return;
    }

    const r0 = this.range[0]!;
    const c0 = this.range[1]!;
    const r1 = this.range[2]!;
    const c1 = this.range[3]!;
    const selecting = this.hasSelection;

    for (let y = 0; y < area.h; y++) {
      const r = y + this.#scrollY;
      if (r >= this.#lines.length) break;
      const line = this.#lines[r]!;
      let x = 0;
      for (let i = this.#scrollX; i < line.length && x < area.w; i++) {
        const inSelection =
          selecting &&
          (r > r0 || (r === r0 && i >= c0)) &&
          (r < r1 || (r === r1 && i < c1));
        const onCursor = !selecting && r === this.#row && i === this.#col;
        const style = inSelection
          ? this.selectionStyle
          : onCursor
            ? this.cursorStyle
            : this.style;
        s.cell(x, y, line[i]!, style);
        x += widthOf(line[i]!);
      }
      // The cursor past the end of its line, and a selection that runs through
      // a line end, both need a cell that has no character in it.
      if (!selecting && r === this.#row && this.#col >= line.length && x < area.w) {
        s.cell(x, y, " ", this.cursorStyle);
      } else if (selecting && r >= r0 && r < r1 && x < area.w) {
        s.cell(x, y, " ", this.selectionStyle);
      }
    }
  }
}
