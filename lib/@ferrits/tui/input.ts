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
// is `ferrits:tui`'s own, which is the same walk that draws, so what a field
// deletes is exactly what it drew.
import { graphemes, widthOf } from "ferrits:tui";
import { Rect } from "./geometry.ts";
import { Align, Color, Line, Span, Style } from "./style.ts";
import { Surface } from "./surface.ts";
import { Event } from "./surface.ts";
import { TextBuffer } from "./rope.ts";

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
/// **A view of a `TextBuffer` and not a document of its own.** It used to hold
/// `string[][]` and rebuild it on every edit, which is right for the paragraph
/// a form asks for and wrong for anything larger: the array is copied whole
/// whenever an edit crosses a line end, so a fifty-thousand-line file cost
/// 212 us a keystroke wherever in it the keystroke was. What is underneath now
/// is `rope.ts`, and what is left here is the part a form needs: the styles,
/// the scroll, the default key map and the drawing.
export class TextArea {
  #buf: TextBuffer;
  #scrollY: number;
  #scrollX: number;
  /// The clusters of the rows on screen, split once per change rather than
  /// once per frame.
  ///
  /// The buffer splits a line where a *cursor* is, which is three lines and is
  /// all an editor drawing runs of text needs. This draws a cell at a time, so
  /// it needs every visible line, and asking the buffer for each of them would
  /// be a grapheme walk per row per frame. Keyed on the document's version, so
  /// a frame in which nothing changed costs nothing.
  #view: string[][];
  #viewFrom: number;
  #viewVersion: number;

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
    this.#buf = new TextBuffer(text);
    this.#scrollY = 0;
    this.#scrollX = 0;
    this.#view = [];
    this.#viewFrom = -1;
    this.#viewVersion = -1;
    this.style = Style.none();
    this.selectionStyle = Style.fore(Color.black).on(Color.cyan);
    this.cursorStyle = Style.none().reverse();
    this.placeholder = "";
    this.placeholderStyle = Style.fore(Color.darkGrey);
    this.tabInserts = false;
    this.tabWidth = 2;
  }

  /// The document itself, for a caller that wants the whole of what a buffer
  /// can do: a second view onto it, the undo stack, a `Rope` to walk.
  get buffer(): TextBuffer {
    return this.#buf;
  }

  get value(): string {
    return this.#buf.value;
  }
  set value(next: string) {
    this.#buf.value = next;
  }

  get rows(): number {
    return this.#buf.rows;
  }
  get row(): number {
    return this.#buf.row;
  }
  get column(): number {
    return this.#buf.column;
  }
  line(i: number): string {
    return this.#buf.line(i);
  }

  get hasSelection(): boolean {
    return this.#buf.hasSelection;
  }

  /// The selection as `[startRow, startCol, endRow, endCol]`, in document
  /// order whichever way round it was made.
  get range(): number[] {
    return this.#buf.range;
  }

  get selection(): string {
    return this.#buf.selection;
  }

  // ------------------------------------------------------- moving about

  moveTo(row: number, col: number, extend: boolean): void {
    this.#buf.moveTo(row, col, extend);
  }
  moveBy(by: number, extend: boolean): void {
    this.#buf.moveBy(by, extend);
  }
  moveLine(by: number, extend: boolean): void {
    this.#buf.moveLine(by, extend);
  }
  home(extend: boolean): void {
    this.#buf.home(extend);
  }
  end(extend: boolean): void {
    this.#buf.end(extend);
  }
  top(extend: boolean): void {
    this.#buf.top(extend);
  }
  bottom(extend: boolean): void {
    this.#buf.bottom(extend);
  }
  selectAll(): void {
    this.#buf.selectAll();
  }
  clearSelection(): void {
    this.#buf.clearSelection();
  }

  // -------------------------------------------------------- changing it

  deleteSelection(): boolean {
    return this.#buf.deleteSelection();
  }
  insert(text: string): void {
    this.#buf.insert(text);
  }
  newline(): void {
    this.#buf.newline();
  }
  backspace(): void {
    this.#buf.backspace();
  }
  deleteForward(): void {
    this.#buf.deleteForward();
  }
  deleteLine(): void {
    this.#buf.deleteLine();
  }
  cut(): string {
    return this.#buf.cut();
  }
  copy(): string {
    return this.#buf.copy();
  }
  paste(text: string): void {
    this.#buf.paste(text);
  }
  /// One step of history. A step is an insert-mode run or a whole operator and
  /// not a keystroke, which is what `UndoStack` groups.
  undo(): boolean {
    return this.#buf.undoStep();
  }
  redo(): boolean {
    return this.#buf.redoStep();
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
    if (b === "ctrl-z") {
      this.undo();
      return true;
    }
    if (b === "ctrl-y") {
      this.redo();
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
    const row = Math.max(0, Math.min(this.#buf.rows - 1, y - area.y + this.#scrollY));
    return [row, this.#buf.indexOf(row, x - area.x + this.#colWidth(row))];
  }

  /// The screen column the horizontal scroll starts at on a given row. The
  /// scroll is counted in clusters, so what it is worth in columns depends on
  /// which line is being asked about.
  #colWidth(row: number): number {
    return this.#buf.columnOf(row, this.#scrollX);
  }

  onMouse(e: Event, area: Rect): boolean {
    if (!e.isMouse || !area.contains(e.x, e.y)) return false;
    if (e.isWheel) {
      this.#scrollY = Math.max(
        0,
        Math.min(this.#buf.rows - 1, this.#scrollY + e.wheel * 3),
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
    const y = this.#buf.row - this.#scrollY;
    if (y < 0 || y >= area.h) return [-1, -1];
    const x =
      this.#buf.columnOf(this.#buf.row, this.#buf.column) -
      this.#buf.columnOf(this.#buf.row, this.#scrollX);
    if (x >= area.w) return [-1, -1];
    return [area.x + x, area.y + y];
  }

  #reveal(area: Rect): void {
    if (area.h <= 0 || area.w <= 0) return;
    const row = this.#buf.row;
    const col = this.#buf.column;
    if (row < this.#scrollY) this.#scrollY = row;
    if (row >= this.#scrollY + area.h) this.#scrollY = row - area.h + 1;
    if (col < this.#scrollX) this.#scrollX = col;
    while (
      this.#buf.columnOf(row, col) - this.#buf.columnOf(row, this.#scrollX) >= area.w
    ) {
      this.#scrollX++;
    }
  }

  get scrollY(): number {
    return this.#scrollY;
  }

  /// The visible rows, split into clusters, if the last split is no longer the
  /// one on screen.
  #window(h: number): void {
    const from = this.#scrollY;
    const to = Math.min(this.#buf.rows, from + h);
    const want = to - from;
    if (
      this.#viewVersion === this.#buf.version &&
      this.#viewFrom === from &&
      this.#view.length === want
    ) {
      return;
    }
    const raw = this.#buf.slice(from, to);
    const out: string[][] = [];
    for (let i = 0; i < raw.length; i++) out.push(graphemes(raw[i]!));
    this.#view = out;
    this.#viewFrom = from;
    this.#viewVersion = this.#buf.version;
  }

  render(s: Surface): void {
    const area = s.area;
    if (area.empty) return;
    this.#reveal(area);
    this.#window(area.h);

    const cursorRow = this.#buf.row;
    const cursorCol = this.#buf.column;
    if (
      this.#buf.rows === 1 &&
      this.#view.length === 1 &&
      this.#view[0]!.length === 0 &&
      this.placeholder !== ""
    ) {
      s.text(0, 0, this.placeholder, this.placeholderStyle);
      if (!this.hasSelection) s.cell(0, 0, " ", this.cursorStyle);
      return;
    }

    const at = this.range;
    const r0 = at[0]!;
    const c0 = at[1]!;
    const r1 = at[2]!;
    const c1 = at[3]!;
    const selecting = this.hasSelection;

    for (let y = 0; y < area.h; y++) {
      const r = y + this.#scrollY;
      if (r >= this.#buf.rows) break;
      const line = this.#view[y]!;
      let x = 0;
      for (let i = this.#scrollX; i < line.length && x < area.w; i++) {
        const inSelection =
          selecting &&
          (r > r0 || (r === r0 && i >= c0)) &&
          (r < r1 || (r === r1 && i < c1));
        const onCursor = !selecting && r === cursorRow && i === cursorCol;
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
      if (!selecting && r === cursorRow && cursorCol >= line.length && x < area.w) {
        s.cell(x, y, " ", this.cursorStyle);
      } else if (selecting && r >= r0 && r < r1 && x < area.w) {
        s.cell(x, y, " ", this.selectionStyle);
      }
    }
  }
}

/// A one-row prompt with a history, which is what `:` is.
///
/// The editing is an `Input`, because that is what it is; what this adds is the
/// prompt character, the history and the rule that walking up into it and back
/// down again leaves what was half-typed where it was.
export class CommandLine {
  /// `":"`, `"/"`, `"?"`. Drawn before the text and not part of it.
  prompt: string;
  input: Input;
  history: string[];
  /// Where in the history the arrows have walked to. `history.length` is "not
  /// in it", which is where a fresh line starts.
  #at: number;
  /// What was typed before walking up into the history, so coming back down
  /// puts it back.
  #pending: string;
  active: boolean;
  style: Style;
  promptStyle: Style;
  /// How many lines to keep. Zero for all of them.
  limit: number;

  constructor() {
    this.prompt = ":";
    this.input = new Input("");
    this.history = [];
    this.#at = 0;
    this.#pending = "";
    this.active = false;
    this.style = Style.none();
    this.promptStyle = Style.fore(Color.cyan);
    this.limit = 200;
  }

  get value(): string {
    return this.input.value;
  }

  /// Open it, with a starting text where a caller has one: `:'<,'>` is a
  /// range put there by the mode that opened it.
  open(prompt: string, initial: string): void {
    this.prompt = prompt;
    this.input.value = initial;
    this.input.end(false);
    this.#at = this.history.length;
    this.#pending = "";
    this.active = true;
  }

  close(): void {
    this.active = false;
    this.input.value = "";
  }

  /// The line, remembered and answered, and the prompt closed.
  ///
  /// A repeat of the last line is not recorded twice, which is what makes the
  /// history worth walking after a `:w` typed five times.
  submit(): string {
    const text = this.input.value;
    if (text !== "" && this.history[this.history.length - 1] !== text) {
      this.history.push(text);
      if (this.limit > 0 && this.history.length > this.limit) this.history.shift();
    }
    this.close();
    return text;
  }

  earlier(): void {
    if (this.#at === this.history.length) this.#pending = this.input.value;
    if (this.#at === 0) return;
    this.#at--;
    this.input.value = this.history[this.#at]!;
    this.input.end(false);
  }

  later(): void {
    if (this.#at >= this.history.length) return;
    this.#at++;
    this.input.value =
      this.#at === this.history.length ? this.#pending : this.history[this.#at]!;
    this.input.end(false);
  }

  /// Answers whether it used the event. `enter` and `escape` are left for the
  /// caller, because what a submitted line means is the program's and there
  /// would be nowhere else to say so.
  onKey(e: Event): boolean {
    if (!this.active || !e.isKey) return false;
    if (e.name === "up") {
      this.earlier();
      return true;
    }
    if (e.name === "down") {
      this.later();
      return true;
    }
    if (e.name === "enter" || e.name === "escape") return false;
    return this.input.onKey(e);
  }

  render(s: Surface): void {
    if (s.area.empty) return;
    const w = s.text(0, 0, this.prompt, this.promptStyle);
    this.input.render(s.sub(new Rect(s.area.x + w, s.area.y, s.area.w - w, 1)));
  }

  /// Where the terminal's cursor belongs, for a caller that shows a real one.
  cursorAt(area: Rect): number[] {
    const w = widthOf(this.prompt);
    return this.input.cursorAt(new Rect(area.x + w, area.y, area.w - w, 1));
  }
}
