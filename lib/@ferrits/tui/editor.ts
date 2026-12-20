// Modal editing, and the pane that draws it.
//
// `ferrits:tui/editor`, which is a surface of its own rather than more of
// `widgets`: what is here is an editor and not a control, and a program that
// wants a form should not compile a mode machine into itself to get one.
//
// **A mode is a function from an event to a method.** Everything below reaches
// the same public methods on `TextBuffer` that a form's key map reaches, and
// nothing here reads an event that was not handed to it. That is the rule the
// controls already follow, and an editor with modes is exactly the program
// that would have fought a dispatcher for it: `d`, `w` and `2` are three keys
// that mean nothing apart and one operation together, and no framework can
// know that on the library's behalf.
import { widthOf } from "ferrits:tui";
import { Rect } from "./geometry.ts";
import { Color, Style } from "./style.ts";
import { Surface, Event } from "./surface.ts";
import { TextBuffer, View, countCells } from "./rope.ts";
import { Highlighter, Markdown, Theme, defaultTheme, languageOf, paint } from "./syntax.ts";
import { Dir, Splits } from "./split.ts";
import { CommandLine } from "./input.ts";
import { Menu, MenuBar, MenuItem } from "./menu.ts";
import { Block, BorderSet } from "./block.ts";
import { VtScreen, keyBytes } from "./vt.ts";
import { Tree, TreeNode, Icons } from "./tree.ts";
import * as pty from "ferrits:pty";
export { VtScreen, keyBytes } from "./vt.ts";

export const Mode = {
  normal: 0,
  insert: 1,
  visual: 2,
  visualLine: 3,
  replace: 4,
  command: 5,
};

export function modeName(mode: number): string {
  if (mode === Mode.insert) return "INSERT";
  if (mode === Mode.visual) return "VISUAL";
  if (mode === Mode.visualLine) return "V-LINE";
  if (mode === Mode.replace) return "REPLACE";
  if (mode === Mode.command) return "COMMAND";
  return "NORMAL";
}

// ---------------------------------------------------------------- registers

/// Where a yank goes and where a put comes from.
///
/// **There is no system clipboard here and cannot be.** A terminal has no
/// portable way to reach one: OSC 52 writes to it and cannot read it back, and
/// nothing else is even that. `"+` is an ordinary register with a name people
/// recognise, and a program that wants the real one writes the escape itself.
export class Registers {
  #text: Map<string, string>;
  #lines: Map<string, boolean>;

  constructor() {
    this.#text = new Map<string, string>();
    this.#lines = new Map<string, boolean>();
  }

  /// A yank or a delete. The unnamed register always gets a copy, which is
  /// what makes `p` after `"ay` still put what was just yanked.
  set(name: string, text: string, linewise: boolean): void {
    const to = name === "" ? "\"" : name;
    this.#text.set(to, text);
    this.#lines.set(to, linewise);
    if (to !== "\"") {
      this.#text.set("\"", text);
      this.#lines.set("\"", linewise);
    }
  }

  get(name: string): string {
    return this.#text.get(name === "" ? "\"" : name) ?? "";
  }

  linewise(name: string): boolean {
    return this.#lines.get(name === "" ? "\"" : name) ?? false;
  }

  get names(): string[] {
    const out: string[] = [];
    for (const k of this.#text.keys()) out.push(k);
    out.sort();
    return out;
  }
}

// ------------------------------------------------------------------ motions

const CLASS_SPACE = 0;
const CLASS_WORD = 1;
const CLASS_PUNCT = 2;

function classOf(cluster: string): number {
  if (cluster === "") return CLASS_SPACE;
  const c = cluster.charCodeAt(0);
  if (c === 32 || c === 9) return CLASS_SPACE;
  if ((c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95 || c >= 128) {
    return CLASS_WORD;
  }
  return CLASS_PUNCT;
}

/// Where a motion lands, and what kind of range it makes.
///
/// `inclusive` is vim's own distinction and is not decoration: `dw` stops
/// before the character `w` landed on and `de` takes the one `e` landed on, so
/// the two differ by exactly this flag and nothing else.
export class Motion {
  row: number;
  col: number;
  linewise: boolean;
  inclusive: boolean;
  ok: boolean;

  constructor(row: number, col: number, linewise: boolean, inclusive: boolean, ok: boolean) {
    this.row = row;
    this.col = col;
    this.linewise = linewise;
    this.inclusive = inclusive;
    this.ok = ok;
  }

  static none(): Motion {
    return new Motion(0, 0, false, false, false);
  }
}

// ---------------------------------------------------------------- the modes

/// The mode machine.
///
/// One method, `key`, and a handful of fields naming what is half-typed. The
/// half-typed part is the whole of why an editor cannot use a dispatcher: `2`,
/// `d` and `w` are three events and one operation, and only something holding
/// the first two can know what the third means.
export class Vim {
  mode: number;
  /// The count being typed, or 0 for none. `2d3w` multiplies, which vim does.
  count: number;
  /// A pending operator: `d`, `c`, `y`, `>`, `<`, or the empty string.
  operator: string;
  operatorCount: number;
  /// A key waiting for its argument: `f`, `F`, `t`, `T`, `r`, `g`, `"`, `m`,
  /// `` ` `` or `'`.
  pending: string;
  /// The register the next operation uses, or the empty string for unnamed.
  register: string;
  registers: Registers;
  /// The last `f`/`t` search, for `;` and `,`.
  lastFind: string;
  lastFindKind: string;
  /// Where visual mode started.
  anchorRow: number;
  anchorCol: number;
  /// Named positions, `ma` and `` `a ``.
  marks: Map<string, number[]>;
  /// What has been typed and not yet resolved, for the corner of a status
  /// line. Vim calls this "showcmd" and it is the only feedback a modal editor
  /// gives that a key was seen at all.
  typed: string;
  /// Whatever the last command wanted to say.
  message: string;
  /// Set when `:` was pressed, for the program to open its command line. It is
  /// a flag rather than a call because what a command line is belongs to the
  /// program and not here.
  wantsCommand: string;
  /// How many columns a `>` shifts by.
  shiftWidth: number;

  constructor() {
    this.mode = Mode.normal;
    this.count = 0;
    this.operator = "";
    this.operatorCount = 0;
    this.pending = "";
    this.register = "";
    this.registers = new Registers();
    this.lastFind = "";
    this.lastFindKind = "";
    this.anchorRow = -1;
    this.anchorCol = -1;
    this.marks = new Map<string, number[]>();
    this.typed = "";
    this.message = "";
    this.wantsCommand = "";
    this.shiftWidth = 2;
  }

  get inVisual(): boolean {
    return this.mode === Mode.visual || this.mode === Mode.visualLine;
  }

  /// Everything half-typed, forgotten. What escape does.
  reset(): void {
    this.count = 0;
    this.operator = "";
    this.operatorCount = 0;
    this.pending = "";
    this.register = "";
    this.typed = "";
  }

  /// One key. Answers whether it was used.
  ///
  /// The view's cursor becomes the buffer's for the duration, because there is
  /// one cursor an edit happens at and this is the window that has it.
  key(e: Event, v: View): boolean {
    if (!e.isKey) return false;
    v.focus();
    const used = this.#dispatch(e, v);
    v.sync();
    return used;
  }

  #dispatch(e: Event, v: View): boolean {
    const b = v.buffer;
    if (this.mode === Mode.insert || this.mode === Mode.replace) return this.#insertKey(e, b);
    return this.#normalKey(e, v, b);
  }

  // ------------------------------------------------------------- insert

  #insertKey(e: Event, b: TextBuffer): boolean {
    const k = e.name;
    if (k === "escape" || e.binding === "ctrl-c") {
      this.leaveInsert(b);
      return true;
    }
    if (k === "enter") {
      b.newline();
      return true;
    }
    if (k === "backspace") {
      b.backspace();
      return true;
    }
    if (k === "delete") {
      b.deleteForward();
      return true;
    }
    if (k === "tab") {
      b.insert(" ".repeat(this.shiftWidth));
      return true;
    }
    if (k === "space") {
      this.#type(b, " ");
      return true;
    }
    if (k === "left") {
      b.moveBy(-1, false);
      return true;
    }
    if (k === "right") {
      b.moveBy(1, false);
      return true;
    }
    if (k === "up") {
      b.moveLine(-1, false);
      return true;
    }
    if (k === "down") {
      b.moveLine(1, false);
      return true;
    }
    if (e.binding === "ctrl-w") {
      b.undo.begin();
      const to = b.column;
      this.#wordLeftIn(b);
      b.replace(b.row, b.column, b.row, to, "");
      return true;
    }
    if (e.ch !== "" && !e.ctrl && !e.alt) {
      this.#type(b, e.ch);
      return true;
    }
    return false;
  }

  /// One character, replacing what is under the cursor in replace mode.
  #type(b: TextBuffer, ch: string): void {
    if (this.mode === Mode.replace && b.column < b.columns(b.row)) {
      b.replace(b.row, b.column, b.row, b.column + 1, ch);
      return;
    }
    b.insert(ch);
  }

  /// Back to normal, which puts the cursor on the character it is after, the
  /// way vim does, and closes the undo step the whole insert was.
  leaveInsert(b: TextBuffer): void {
    this.mode = Mode.normal;
    b.undo.commit();
    if (b.column > 0) b.moveTo(b.row, b.column - 1, false);
    this.reset();
  }

  #enterInsert(b: TextBuffer): void {
    this.mode = Mode.insert;
    b.undo.begin();
    this.typed = "";
  }

  // ------------------------------------------------------------- normal

  #normalKey(e: Event, v: View, b: TextBuffer): boolean {
    const k = e.name;
    if (k === "escape" || e.binding === "ctrl-c") {
      if (this.inVisual) {
        this.mode = Mode.normal;
        b.clearSelection();
      }
      this.reset();
      return true;
    }

    // A key waiting for its argument.
    if (this.pending !== "") return this.#argument(e, v, b);

    const ch = e.ch;
    // Counts. `0` is a motion when nothing is counted yet, which is the one
    // place a digit is not a digit.
    if (ch >= "1" && ch <= "9") {
      this.count = this.count * 10 + (ch.charCodeAt(0) - 48);
      this.typed += ch;
      return true;
    }
    if (ch === "0" && this.count > 0) {
      this.count = this.count * 10;
      this.typed += ch;
      return true;
    }

    if (ch === "\"") {
      this.pending = "\"";
      this.typed += ch;
      return true;
    }

    // The arrows and the named keys, which mean what `hjkl` mean.
    if (k === "left") return this.#applyMotion(this.#simple(b, -1, 0), v, b);
    if (k === "right") return this.#applyMotion(this.#simple(b, 1, 0), v, b);
    if (k === "up") return this.#applyMotion(this.#simple(b, 0, -1), v, b);
    if (k === "down") return this.#applyMotion(this.#simple(b, 0, 1), v, b);
    if (k === "home") return this.#applyMotion(new Motion(b.row, 0, false, false, true), v, b);
    if (k === "end") {
      return this.#applyMotion(new Motion(b.row, b.columns(b.row), false, false, true), v, b);
    }
    if (k === "pageup" || e.binding === "ctrl-b") {
      return this.#applyMotion(this.#simple(b, 0, -20), v, b);
    }
    if (k === "pagedown" || e.binding === "ctrl-f") {
      return this.#applyMotion(this.#simple(b, 0, 20), v, b);
    }
    if (e.binding === "ctrl-d") return this.#applyMotion(this.#simple(b, 0, 10), v, b);
    if (e.binding === "ctrl-u") return this.#applyMotion(this.#simple(b, 0, -10), v, b);
    if (e.binding === "ctrl-r") {
      this.message = b.redoStep() ? "" : "already at the newest change";
      this.#clampEnd(b);
      this.reset();
      return true;
    }

    if (ch === "") return false;
    return this.#command(ch, v, b);
  }

  /// A key that was waiting for one more.
  #argument(e: Event, v: View, b: TextBuffer): boolean {
    const what = this.pending;
    const ch = e.ch;
    this.pending = "";
    if (e.name === "escape") {
      this.reset();
      return true;
    }
    if (what === "\"") {
      this.register = ch;
      this.typed += ch;
      return true;
    }
    if (what === "r") {
      if (ch === "") return true;
      const n = Math.max(1, this.count);
      if (b.column + n <= b.columns(b.row)) {
        b.undo.begin();
        b.replace(b.row, b.column, b.row, b.column + n, ch.repeat(n));
        b.undo.commit();
        b.moveTo(b.row, b.column - 1, false);
      }
      this.reset();
      return true;
    }
    if (what === "m") {
      if (ch !== "") this.marks.set(ch, [b.row, b.column]);
      this.reset();
      return true;
    }
    if (what === "`" || what === "'") {
      const at = this.marks.get(ch);
      if (at !== undefined) {
        return this.#applyMotion(
          new Motion(at[0]!, what === "'" ? 0 : at[1]!, what === "'", false, true),
          v,
          b,
        );
      }
      this.reset();
      return true;
    }
    if (what === "g") {
      if (ch === "g") {
        const row = this.count > 0 ? this.count - 1 : 0;
        return this.#applyMotion(new Motion(row, 0, true, false, true), v, b);
      }
      this.reset();
      return true;
    }
    if (what === "z") {
      // `zz`, `zt`, `zb`: where the cursor's line sits on the screen. The pane
      // reads `scrollWanted` on the next frame, because only it knows how tall
      // the window is.
      if (ch === "z" || ch === "t" || ch === "b") this.scrollWanted = ch;
      this.reset();
      return true;
    }
    if (what === "f" || what === "F" || what === "t" || what === "T") {
      if (ch === "") {
        this.reset();
        return true;
      }
      this.lastFind = ch;
      this.lastFindKind = what;
      return this.#applyMotion(this.#find(b, what, ch, Math.max(1, this.count)), v, b);
    }
    this.reset();
    return true;
  }

  /// Where `zz` and friends want the view put, read and cleared by the pane.
  scrollWanted: string = "";

  #command(ch: string, v: View, b: TextBuffer): boolean {
    // `2d3w` is six words: the count before the operator multiplies the one
    // after it, which is vim's own rule and is why there are two of them.
    const n = Math.max(1, this.count) * (this.operator === "" ? 1 : Math.max(1, this.operatorCount));

    // Motions, which are also what an operator waits for.
    if (ch === "h") return this.#applyMotion(this.#simple(b, -n, 0), v, b);
    if (ch === "l" || ch === " ") return this.#applyMotion(this.#simple(b, n, 0), v, b);
    if (ch === "j") return this.#applyMotion(this.#down(b, n), v, b);
    if (ch === "k") return this.#applyMotion(this.#down(b, -n), v, b);
    if (ch === "0") return this.#applyMotion(new Motion(b.row, 0, false, false, true), v, b);
    if (ch === "^") {
      return this.#applyMotion(new Motion(b.row, firstNonBlank(b, b.row), false, false, true), v, b);
    }
    if (ch === "$") {
      const row = b.row + (n - 1) < b.rows ? b.row + (n - 1) : b.rows - 1;
      return this.#applyMotion(new Motion(row, b.columns(row), false, false, true), v, b);
    }
    if (ch === "G") {
      const row = this.count > 0 ? Math.min(this.count - 1, b.rows - 1) : b.rows - 1;
      return this.#applyMotion(new Motion(row, firstNonBlank(b, row), true, false, true), v, b);
    }
    if (ch === "w" || ch === "W") {
      const big = ch === "W";
      // Two of vim's own special cases, and both are what people mean rather
      // than what the motion says. `cw` on a word changes the word and not the
      // space after it, which is `ce`; and `dw` on the last word of a line
      // stops at that line's end instead of pulling the next line up.
      if (this.operator === "c" && onWord(b, big)) {
        return this.#applyMotion(this.#wordEnd(b, n, big), v, b);
      }
      const m = this.#wordForward(b, n, big);
      if (this.operator !== "" && m.row > b.row) {
        return this.#applyMotion(new Motion(b.row, b.columns(b.row), false, false, true), v, b);
      }
      return this.#applyMotion(m, v, b);
    }
    if (ch === "b") return this.#applyMotion(this.#wordBack(b, n, false), v, b);
    if (ch === "B") return this.#applyMotion(this.#wordBack(b, n, true), v, b);
    if (ch === "e") return this.#applyMotion(this.#wordEnd(b, n, false), v, b);
    if (ch === "E") return this.#applyMotion(this.#wordEnd(b, n, true), v, b);
    if (ch === "{") return this.#applyMotion(this.#paragraph(b, -n), v, b);
    if (ch === "}") return this.#applyMotion(this.#paragraph(b, n), v, b);
    if (ch === "f" || ch === "F" || ch === "t" || ch === "T") {
      this.pending = ch;
      this.typed += ch;
      return true;
    }
    if (ch === ";" || ch === ",") {
      if (this.lastFind === "") return true;
      const kind = ch === ";" ? this.lastFindKind : flip(this.lastFindKind);
      return this.#applyMotion(this.#find(b, kind, this.lastFind, n), v, b);
    }
    if (ch === "g") {
      this.pending = "g";
      this.typed += ch;
      return true;
    }
    if (ch === "z") {
      this.pending = "z";
      this.typed += ch;
      return true;
    }
    if (ch === "m" || ch === "`" || ch === "'") {
      this.pending = ch;
      this.typed += ch;
      return true;
    }

    // Operators. A second one that repeats the first is the line, which is
    // what `dd`, `yy` and `cc` are.
    if (ch === "d" || ch === "c" || ch === "y" || ch === ">" || ch === "<") {
      if (this.inVisual) {
        this.#applyToSelection(ch, b);
        return true;
      }
      if (this.operator === ch) {
        this.#lineOperator(ch, b, n);
        return true;
      }
      if (this.operator !== "") {
        this.reset();
        return true;
      }
      this.operator = ch;
      this.operatorCount = this.count;
      this.count = 0;
      this.typed += ch;
      return true;
    }

    // Everything below acts now, so a pending operator is a mistake.
    if (this.operator !== "") {
      this.reset();
      return true;
    }

    if (ch === "i") {
      this.#enterInsert(b);
      return true;
    }
    if (ch === "a") {
      if (b.column < b.columns(b.row)) b.moveTo(b.row, b.column + 1, false);
      this.#enterInsert(b);
      return true;
    }
    if (ch === "I") {
      b.moveTo(b.row, firstNonBlank(b, b.row), false);
      this.#enterInsert(b);
      return true;
    }
    if (ch === "A") {
      b.end(false);
      this.#enterInsert(b);
      return true;
    }
    if (ch === "o" || ch === "O") {
      b.undo.begin();
      const indent = leadingSpace(b, b.row);
      if (ch === "o") {
        b.end(false);
        b.insert("\n" + indent);
      } else {
        b.moveTo(b.row, 0, false);
        b.insert(indent + "\n");
        b.moveTo(b.row - 1, indent.length, false);
      }
      this.mode = Mode.insert;
      this.typed = "";
      return true;
    }
    if (ch === "R") {
      this.mode = Mode.replace;
      b.undo.begin();
      return true;
    }
    if (ch === "r") {
      this.pending = "r";
      this.typed += ch;
      return true;
    }
    if (ch === "v" || ch === "V") {
      const want = ch === "v" ? Mode.visual : Mode.visualLine;
      if (this.mode === want) {
        this.mode = Mode.normal;
        b.clearSelection();
      } else {
        this.mode = want;
        this.anchorRow = b.row;
        this.anchorCol = b.column;
      }
      this.reset();
      return true;
    }
    if (ch === "x") {
      const to = Math.min(b.columns(b.row), b.column + n);
      if (to > b.column) {
        b.undo.begin();
        this.registers.set(this.register, b.textIn(b.row, b.column, b.row, to), false);
        b.replace(b.row, b.column, b.row, to, "");
        b.undo.commit();
        this.#clampEnd(b);
      }
      this.reset();
      return true;
    }
    if (ch === "X") {
      const from = Math.max(0, b.column - n);
      if (from < b.column) {
        b.undo.begin();
        this.registers.set(this.register, b.textIn(b.row, from, b.row, b.column), false);
        b.replace(b.row, from, b.row, b.column, "");
        b.undo.commit();
      }
      this.reset();
      return true;
    }
    if (ch === "D" || ch === "C") {
      b.undo.begin();
      this.registers.set(this.register, b.textIn(b.row, b.column, b.row, b.columns(b.row)), false);
      b.replace(b.row, b.column, b.row, b.columns(b.row), "");
      b.undo.commit();
      if (ch === "C") this.#enterInsert(b);
      else this.reset();
      return true;
    }
    if (ch === "S") {
      b.undo.begin();
      const indent = leadingSpace(b, b.row);
      this.registers.set(this.register, b.line(b.row) + "\n", true);
      b.replace(b.row, 0, b.row, b.columns(b.row), indent);
      this.mode = Mode.insert;
      this.typed = "";
      return true;
    }
    if (ch === "s") {
      const to = Math.min(b.columns(b.row), b.column + n);
      b.undo.begin();
      this.registers.set(this.register, b.textIn(b.row, b.column, b.row, to), false);
      b.replace(b.row, b.column, b.row, to, "");
      this.mode = Mode.insert;
      this.typed = "";
      return true;
    }
    if (ch === "p" || ch === "P") {
      this.#put(b, ch === "p", n);
      return true;
    }
    if (ch === "u") {
      this.message = b.undoStep() ? "" : "already at the oldest change";
      // A step that took characters off the end of the line can leave the
      // cursor past it, and normal mode's cursor sits *on* a character.
      this.#clampEnd(b);
      this.reset();
      return true;
    }
    if (ch === "J") {
      this.#join(b, n);
      return true;
    }
    if (ch === ":") {
      this.wantsCommand = this.inVisual ? "'<,'>" : "";
      this.mode = Mode.command;
      this.reset();
      return true;
    }
    if (ch === "/" || ch === "?") {
      this.wantsCommand = ch;
      this.mode = Mode.command;
      this.reset();
      return true;
    }
    this.reset();
    return false;
  }

  // ---------------------------------------------------------- the motions

  #simple(b: TextBuffer, dx: number, dy: number): Motion {
    if (dy !== 0) return this.#down(b, dy);
    const col = Math.max(0, Math.min(b.columns(b.row), b.column + dx));
    return new Motion(b.row, col, false, false, true);
  }

  #down(b: TextBuffer, by: number): Motion {
    const row = Math.max(0, Math.min(b.rows - 1, b.row + by));
    const col = Math.min(b.wanted, b.columns(row));
    return new Motion(row, col, true, false, true);
  }

  #wordForward(b: TextBuffer, n: number, big: boolean): Motion {
    let row = b.row;
    let col = b.column;
    for (let k = 0; k < n; k++) {
      const at = stepWord(b, row, col, big);
      row = at[0]!;
      col = at[1]!;
    }
    return new Motion(row, col, false, false, true);
  }

  #wordBack(b: TextBuffer, n: number, big: boolean): Motion {
    let row = b.row;
    let col = b.column;
    for (let k = 0; k < n; k++) {
      const at = stepWordBack(b, row, col, big);
      row = at[0]!;
      col = at[1]!;
    }
    return new Motion(row, col, false, false, true);
  }

  #wordEnd(b: TextBuffer, n: number, big: boolean): Motion {
    let row = b.row;
    let col = b.column;
    for (let k = 0; k < n; k++) {
      const at = stepWordEnd(b, row, col, big);
      row = at[0]!;
      col = at[1]!;
    }
    return new Motion(row, col, false, true, true);
  }

  #paragraph(b: TextBuffer, by: number): Motion {
    const step = by < 0 ? -1 : 1;
    let left = Math.abs(by);
    let row = b.row;
    while (left > 0) {
      row += step;
      while (row > 0 && row < b.rows - 1 && b.line(row) !== "") row += step;
      if (row <= 0) {
        row = 0;
        break;
      }
      if (row >= b.rows - 1) {
        row = b.rows - 1;
        break;
      }
      left--;
    }
    return new Motion(row, 0, false, false, true);
  }

  #find(b: TextBuffer, kind: string, ch: string, n: number): Motion {
    const cells = b.cells(b.row);
    const forward = kind === "f" || kind === "t";
    let at = b.column;
    for (let k = 0; k < n; k++) {
      let i = forward ? at + 1 : at - 1;
      // `t` sits one short of its target, so a repeat has to start past that
      // one or `;` never moves.
      if (kind === "t" && k === 0 && cells[i] === ch) i++;
      if (kind === "T" && k === 0 && cells[i] === ch) i--;
      let found = -1;
      while (i >= 0 && i < cells.length) {
        if (cells[i] === ch) {
          found = i;
          break;
        }
        i += forward ? 1 : -1;
      }
      if (found < 0) return Motion.none();
      at = found;
    }
    if (kind === "t") at -= 1;
    if (kind === "T") at += 1;
    return new Motion(b.row, at, false, forward, true);
  }

  // ------------------------------------------------------- applying them

  #applyMotion(m: Motion, v: View, b: TextBuffer): boolean {
    if (!m.ok) {
      this.reset();
      return true;
    }
    if (this.operator !== "") {
      this.#operate(this.operator, b, m);
      return true;
    }
    if (this.inVisual) {
      b.select(this.anchorRow, this.anchorCol, m.row, m.col);
    } else {
      b.moveTo(m.row, m.col, false);
      this.#clampEnd(b);
    }
    this.count = 0;
    this.typed = "";
    return true;
  }

  /// The cursor sits *on* a character in normal mode and may sit past the last
  /// one in insert mode, which is the difference between the two that a person
  /// notices without being able to name.
  #clampEnd(b: TextBuffer): void {
    if (this.mode !== Mode.normal && this.mode !== Mode.visual) return;
    const n = b.columns(b.row);
    if (n > 0 && b.column >= n) b.moveTo(b.row, n - 1, false);
  }

  #operate(op: string, b: TextBuffer, m: Motion): void {
    const fromRow = b.row;
    const fromCol = b.column;
    let r0 = fromRow;
    let c0 = fromCol;
    let r1 = m.row;
    let c1 = m.col;
    if (r1 < r0 || (r1 === r0 && c1 < c0)) {
      r0 = m.row;
      c0 = m.col;
      r1 = fromRow;
      c1 = fromCol;
    }
    if (m.linewise) {
      this.#applyLines(op, b, r0, r1);
      return;
    }
    if (m.inclusive) c1 = Math.min(b.columns(r1), c1 + 1);
    b.undo.begin();
    const text = b.textIn(r0, c0, r1, c1);
    if (op === "y") {
      this.registers.set(this.register, text, false);
      b.moveTo(r0, c0, false);
    } else if (op === ">" || op === "<") {
      this.#shift(b, r0, r1, op === ">");
    } else {
      this.registers.set(this.register, text, false);
      b.replace(r0, c0, r1, c1, "");
      if (op === "c") this.mode = Mode.insert;
    }
    if (op !== "c") b.undo.commit();
    this.reset();
    if (op === "c") this.typed = "";
  }

  #applyLines(op: string, b: TextBuffer, r0: number, r1: number): void {
    const first = Math.max(0, r0);
    const last = Math.min(b.rows - 1, r1);
    b.undo.begin();
    if (op === "y") {
      this.registers.set(this.register, b.slice(first, last + 1).join("\n") + "\n", true);
      b.moveTo(first, b.column, false);
      b.undo.commit();
      this.reset();
      return;
    }
    if (op === ">" || op === "<") {
      this.#shift(b, first, last, op === ">");
      b.undo.commit();
      this.reset();
      return;
    }
    if (op === "c") {
      // `cc` keeps the line and its indent and empties the rest, which is what
      // makes it different from `dd` followed by `O`.
      const indent = leadingSpace(b, first);
      this.registers.set(this.register, b.slice(first, last + 1).join("\n") + "\n", true);
      if (last > first) b.replace(first, 0, last, b.columns(last), indent);
      else b.replace(first, 0, first, b.columns(first), indent);
      this.mode = Mode.insert;
      this.reset();
      this.typed = "";
      return;
    }
    this.registers.set(this.register, b.deleteLines(first, last), true);
    b.undo.commit();
    this.#clampEnd(b);
    this.reset();
  }

  #lineOperator(op: string, b: TextBuffer, n: number): void {
    const last = Math.min(b.rows - 1, b.row + n - 1);
    this.#applyLines(op, b, b.row, last);
  }

  #applyToSelection(op: string, b: TextBuffer): void {
    const at = b.range;
    const linewise = this.mode === Mode.visualLine;
    this.mode = Mode.normal;
    if (linewise) {
      this.#applyLines(op, b, at[0]!, at[2]!);
      b.clearSelection();
      return;
    }
    b.undo.begin();
    const c1 = Math.min(b.columns(at[2]!), at[3]! + 1);
    const text = b.textIn(at[0]!, at[1]!, at[2]!, c1);
    if (op === "y") {
      this.registers.set(this.register, text, false);
      b.moveTo(at[0]!, at[1]!, false);
      b.undo.commit();
    } else if (op === ">" || op === "<") {
      this.#shift(b, at[0]!, at[2]!, op === ">");
      b.undo.commit();
    } else {
      this.registers.set(this.register, text, false);
      b.replace(at[0]!, at[1]!, at[2]!, c1, "");
      if (op === "c") this.mode = Mode.insert;
      else b.undo.commit();
    }
    b.clearSelection();
    this.reset();
  }

  #shift(b: TextBuffer, r0: number, r1: number, right: boolean): void {
    const pad = " ".repeat(this.shiftWidth);
    for (let r = r0; r <= r1 && r < b.rows; r++) {
      const line = b.line(r);
      if (right) {
        if (line === "") continue;
        b.replace(r, 0, r, 0, pad);
      } else {
        let take = 0;
        while (take < this.shiftWidth && line.charCodeAt(take) === 32) take++;
        if (take > 0) b.replace(r, 0, r, take, "");
      }
    }
    b.moveTo(r0, firstNonBlank(b, r0), false);
  }

  #put(b: TextBuffer, after: boolean, n: number): void {
    const text = this.registers.get(this.register);
    if (text === "") {
      this.reset();
      return;
    }
    b.undo.begin();
    if (this.registers.linewise(this.register)) {
      const body = text.endsWith("\n") ? text.slice(0, text.length - 1) : text;
      const block = repeatLines(body, n);
      if (after) {
        b.moveTo(b.row, b.columns(b.row), false);
        b.insert("\n" + block);
      } else {
        b.moveTo(b.row, 0, false);
        b.insert(block + "\n");
        b.moveTo(b.row - countLines(block), 0, false);
      }
      b.moveTo(b.row, firstNonBlank(b, b.row), false);
    } else {
      if (after && b.columns(b.row) > 0) b.moveTo(b.row, b.column + 1, false);
      b.insert(text.repeat(n));
      if (b.column > 0) b.moveTo(b.row, b.column - 1, false);
    }
    b.undo.commit();
    this.reset();
  }

  #join(b: TextBuffer, n: number): void {
    const times = Math.max(1, n - 1);
    b.undo.begin();
    for (let k = 0; k < times; k++) {
      if (b.row + 1 >= b.rows) break;
      const end = b.columns(b.row);
      const next = b.line(b.row + 1);
      let cut = 0;
      while (cut < next.length && (next.charCodeAt(cut) === 32 || next.charCodeAt(cut) === 9)) cut++;
      // One space between them, which is what `J` does and what a plain
      // deletion of the newline does not.
      b.replace(b.row, end, b.row + 1, cut, end > 0 ? " " : "");
      b.moveTo(b.row, end, false);
    }
    b.undo.commit();
    this.reset();
  }

  #wordLeftIn(b: TextBuffer): void {
    const at = stepWordBack(b, b.row, b.column, false);
    b.moveTo(at[0]!, at[1]!, false);
  }
}

function flip(kind: string): string {
  if (kind === "f") return "F";
  if (kind === "F") return "f";
  if (kind === "t") return "T";
  return "t";
}

/// Whether the cursor is on a word character, which is what decides whether
/// `cw` means `ce`.
function onWord(b: TextBuffer, big: boolean): boolean {
  const cells = b.cells(b.row);
  const at = b.column;
  return at < cells.length && klass(cells[at]!, big) !== CLASS_SPACE;
}

function firstNonBlank(b: TextBuffer, row: number): number {
  const cells = b.cells(row);
  let i = 0;
  while (i < cells.length && classOf(cells[i]!) === CLASS_SPACE) i++;
  return i >= cells.length && cells.length > 0 ? cells.length - 1 : i;
}

function leadingSpace(b: TextBuffer, row: number): string {
  const line = b.line(row);
  let i = 0;
  while (i < line.length && (line.charCodeAt(i) === 32 || line.charCodeAt(i) === 9)) i++;
  return line.slice(0, i);
}

function countLines(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i++) if (s.charCodeAt(i) === 10) n++;
  return n;
}

function repeatLines(body: string, n: number): string {
  if (n <= 1) return body;
  const out: string[] = [];
  for (let i = 0; i < n; i++) out.push(body);
  return out.join("\n");
}

/// The next word's first character, across line ends.
function stepWord(b: TextBuffer, row: number, col: number, big: boolean): number[] {
  let r = row;
  let c = col;
  let cells = b.cells(r);
  const here = c < cells.length ? klass(cells[c]!, big) : CLASS_SPACE;
  // Off the end of the run this is in.
  while (c < cells.length && klass(cells[c]!, big) === here && here !== CLASS_SPACE) c++;
  // Then over whatever whitespace follows, taking line ends as whitespace.
  while (true) {
    if (c >= cells.length) {
      if (r + 1 >= b.rows) return [r, Math.max(0, cells.length - 1)];
      r++;
      c = 0;
      cells = b.cells(r);
      // An empty line is a word of its own, which is what makes `w` stop on
      // the blank line between two paragraphs.
      if (cells.length === 0) return [r, 0];
      continue;
    }
    if (klass(cells[c]!, big) !== CLASS_SPACE) return [r, c];
    c++;
  }
}

function stepWordBack(b: TextBuffer, row: number, col: number, big: boolean): number[] {
  let r = row;
  let c = col - 1;
  let cells = b.cells(r);
  while (true) {
    if (c < 0) {
      if (r === 0) return [0, 0];
      r--;
      cells = b.cells(r);
      c = cells.length - 1;
      if (cells.length === 0) return [r, 0];
      continue;
    }
    if (klass(cells[c]!, big) !== CLASS_SPACE) break;
    c--;
  }
  const kind = klass(cells[c]!, big);
  while (c > 0 && klass(cells[c - 1]!, big) === kind) c--;
  return [r, c];
}

function stepWordEnd(b: TextBuffer, row: number, col: number, big: boolean): number[] {
  let r = row;
  let c = col + 1;
  let cells = b.cells(r);
  while (true) {
    if (c >= cells.length) {
      if (r + 1 >= b.rows) return [r, Math.max(0, cells.length - 1)];
      r++;
      c = 0;
      cells = b.cells(r);
      continue;
    }
    if (klass(cells[c]!, big) !== CLASS_SPACE) break;
    c++;
  }
  const kind = klass(cells[c]!, big);
  while (c + 1 < cells.length && klass(cells[c + 1]!, big) === kind) c++;
  return [r, c];
}

/// `W`, `B` and `E` treat punctuation as part of a word, which is the whole of
/// what the capital means.
function klass(cluster: string, big: boolean): number {
  const k = classOf(cluster);
  return big && k === CLASS_PUNCT ? CLASS_WORD : k;
}

// ------------------------------------------------------------------- pane

/// A window's worth of a document, drawn.
///
/// The gutter, the highlighting, the line under the cursor and the selection.
/// The status line is not here, because what a status line says is the
/// program's: which file, which branch, how many errors.
///
/// **The selection and the cursor are restyled and not drawn.** A terminal has
/// one grid and nothing above termbox can read a cell back, so a cursor drawn
/// as a cell of its own would have to know which character it was covering.
/// Painting the text first and changing the colours of the cells afterwards is
/// one pass either way and cannot lose a character.
export class Pane {
  view: View;
  highlighter: Highlighter;
  theme: Theme;
  numbers: boolean;
  /// Distance from the cursor rather than the line's own number, which is what
  /// makes `5j` a thing you can read off the screen instead of counting.
  relative: boolean;
  gutterStyle: Style;
  currentGutterStyle: Style;
  currentLine: number;
  selectionBg: number;
  emptyStyle: Style;
  /// Rows kept above and below the cursor when it moves, `scrolloff`.
  scrollOff: number;

  constructor(view: View, highlighter: Highlighter) {
    this.view = view;
    this.highlighter = highlighter;
    this.theme = defaultTheme();
    this.numbers = true;
    this.relative = false;
    this.gutterStyle = Style.fore(Color.darkGrey);
    this.currentGutterStyle = Style.fore(Color.yellow);
    this.currentLine = 0x1c_1c_20;
    this.selectionBg = 0x3a_3f_4b;
    this.emptyStyle = Style.fore(Color.darkGrey);
    this.scrollOff = 2;
  }

  /// How wide the gutter is, which the caller needs to place a click.
  gutter(): number {
    if (!this.numbers) return 0;
    const rows = this.view.buffer.rows;
    let digits = 1;
    let n = rows;
    while (n >= 10) {
      n = Math.floor(n / 10);
      digits++;
    }
    return Math.max(4, digits + 1) + 1;
  }

  /// The area the text itself gets.
  body(area: Rect): Rect {
    const g = this.gutter();
    return new Rect(area.x + g, area.y, Math.max(0, area.w - g), area.h);
  }

  /// Put the cursor's line at the top, middle or bottom, which is `zt`, `zz`
  /// and `zb`. Here rather than in `Vim` because only a pane knows how tall it
  /// is.
  place(where: string, area: Rect): void {
    const v = this.view;
    if (where === "z") v.scrollY = Math.max(0, v.row - Math.floor(area.h / 2));
    else if (where === "t") v.scrollY = v.row;
    else if (where === "b") v.scrollY = Math.max(0, v.row - area.h + 1);
  }

  /// Which row and column a screen position falls on.
  positionAt(area: Rect, x: number, y: number): number[] {
    return this.view.positionAt(this.body(area), x, y);
  }

  onMouse(e: Event, area: Rect): boolean {
    if (!e.isMouse || !area.contains(e.x, e.y)) return false;
    const body = this.body(area);
    if (e.isWheel) {
      this.view.scrollBy(e.wheel * 3, body);
      return true;
    }
    if (!e.isPress && !e.isDrag) return false;
    const at = this.view.positionAt(body, e.x, e.y);
    const b = this.view.buffer;
    if (e.isDrag) b.select(this.view.anchorRow, this.view.anchorCol, at[0]!, at[1]!);
    else b.moveTo(at[0]!, at[1]!, false);
    this.view.sync();
    return true;
  }

  render(s: Surface, focused: boolean, mode: number): void {
    const area = s.area;
    if (area.empty) return;
    const v = this.view;
    const b = v.buffer;
    const body = this.body(area);
    const inner = new Rect(0, 0, body.w, body.h);

    // `scrolloff` before the reveal, so the cursor is kept off the edge rather
    // than pushed to it and pulled back on the next frame.
    const keep = Math.min(this.scrollOff, Math.floor(area.h / 2));
    if (v.row - keep < v.scrollY) v.scrollY = Math.max(0, v.row - keep);
    if (v.row + keep >= v.scrollY + area.h) v.scrollY = v.row + keep - area.h + 1;
    v.reveal(new Rect(body.x, body.y, body.w, body.h));

    // Where the document changed is where the line states stop being right,
    // and nowhere above it. Without this a keystroke at line 2,500 rescanned
    // every line above the window to find the state at the top of it.
    const dirty = b.dirtyFrom;
    if (dirty >= 0) this.highlighter.invalidate(dirty);
    const rows = Math.min(area.h, b.rows - v.scrollY);
    this.highlighter.window(v.scrollY, rows < 0 ? 0 : rows, b.version, (a, z) => b.slice(a, z));

    const gutterWidth = this.gutter();
    const skip = b.columnOf(v.row, v.scrollX);
    for (let y = 0; y < area.h; y++) {
      const row = y + v.scrollY;
      if (row >= b.rows) {
        // Past the end of the file, which vim marks rather than leaving blank.
        if (gutterWidth > 0) s.text(0, y, "~", this.emptyStyle);
        continue;
      }
      if (gutterWidth > 0) {
        const shown = this.relative && row !== v.row
          ? Math.abs(row - v.row)
          : row + 1;
        const label = `${shown}`;
        const style = row === v.row ? this.currentGutterStyle : this.gutterStyle;
        s.textIn(Math.max(0, gutterWidth - 2 - label.length + 1), y, label.length, label, style);
      }
      paint(
        s.sub(new Rect(body.x, body.y + y, body.w, 1)),
        0,
        this.highlighter.text(y),
        this.highlighter.tokens(y),
        this.theme,
        skip,
        body.w,
      );
    }

    // The line the cursor is on, then the selection over it, then the cursor
    // over that. Each one is a restyle of what is already there, so the order
    // is only about which colour wins and never about losing a character.
    const cursorY = v.row - v.scrollY;
    if (focused && cursorY >= 0 && cursorY < area.h && this.currentLine !== 0) {
      s.sub(new Rect(area.x, area.y + cursorY, area.w, 1)).tint(this.currentLine);
    }
    if (b.hasSelection && mode !== Mode.insert) {
      this.#tintSelection(s, body, mode);
    }
    if (focused && cursorY >= 0 && cursorY < area.h && mode !== Mode.insert) {
      const x = b.columnOf(v.row, Math.min(b.columns(v.row), v.col)) - skip;
      const w = Math.max(1, widthAt(b, v.row, v.col));
      if (x >= 0 && x < inner.w) {
        s.sub(new Rect(body.x + x, body.y + cursorY, Math.min(w, inner.w - x), 1)).reverse();
      }
    }
  }

  #tintSelection(s: Surface, body: Rect, mode: number): void {
    const v = this.view;
    const b = v.buffer;
    const at = b.range;
    const r0 = at[0]!;
    const c0 = at[1]!;
    const r1 = at[2]!;
    const c1 = at[3]!;
    const skip = b.columnOf(v.row, v.scrollX);
    for (let row = Math.max(r0, v.scrollY); row <= r1 && row - v.scrollY < body.h; row++) {
      const y = row - v.scrollY;
      const line = mode === Mode.visualLine;
      const from = line || row > r0 ? 0 : b.columnOf(row, c0) - skip;
      // Charwise visual takes the character under the cursor too, which is why
      // the end is one past it and not at it.
      const toCol = line ? b.columns(row) : row < r1 ? b.columns(row) : Math.min(b.columns(row), c1 + 1);
      const to = b.columnOf(row, toCol) - skip;
      const x = Math.max(0, from);
      const w = Math.min(body.w - x, (row < r1 || line ? body.w : to) - x);
      if (w > 0) s.sub(new Rect(body.x + x, body.y + y, w, 1)).tint(this.selectionBg);
    }
  }
}

/// How many columns the character under the cursor takes, so a block cursor
/// over a wide glyph covers the glyph and not half of it.
function widthAt(b: TextBuffer, row: number, col: number): number {
  const cells = b.cells(row);
  if (col >= cells.length) return 1;
  return b.columnOf(row, col + 1) - b.columnOf(row, col);
}

// ------------------------------------------------------------------ files

/// A document with a name, and whether it has been changed since it was read.
export class Doc {
  name: string;
  buffer: TextBuffer;
  /// The undo depth the last write happened at, which is how "modified" is
  /// decided without keeping a second copy of the text to compare against.
  saved: number;

  constructor(name: string, text: string) {
    this.name = name;
    this.buffer = new TextBuffer(text);
    this.saved = 0;
  }

  get modified(): boolean {
    return this.buffer.undo.depth !== this.saved;
  }

  marksaved(): void {
    this.saved = this.buffer.undo.depth;
  }
}

// ----------------------------------------------------------------- the app

/// The editor: windows over documents, a menu bar, a command line and the
/// modes.
///
/// **It does no file I/O.** `read`, `write` and `quit` are functions the
/// program supplies, because `lib/@ferrits/tui/` has no business importing `node:fs`
/// and because that is what lets a recorded scene drive the same editor over
/// documents that were never on a disk.
export class Editor {
  splits: Splits;
  docs: Doc[];
  /// The document each window is showing, and where that window is looking.
  windows: Map<string, number>;
  views: Map<string, View>;
  panes: Map<string, Pane>;
  current: string;
  vim: Vim;
  command: CommandLine;
  bar: MenuBar;
  message: string;
  /// The last `/` search, for `n` and `N`.
  search: string;
  searchBack: boolean;
  running: boolean;
  theme: Theme;
  showNumbers: boolean;
  relativeNumbers: boolean;
  /// Windows showing a child on a pseudoterminal rather than a document. A
  /// second map and not a field on the window, because a window is a name here
  /// and what it shows is what a lookup answers.
  shells: Map<string, Shell>;
  explorer: Explorer;
  /// Whether the keyboard is in the file tree rather than in a window.
  onExplorer: boolean;
  /// What `:term` runs, which a program sets from `$SHELL`.
  shellCommand: string;
  /// What a right click opens. An ordinary `Menu`, so a program can put its
  /// own items in it or read which one was chosen.
  context: Menu;

  read: (path: string) => string | undefined;
  write: (path: string, text: string) => boolean;

  #nextWindow: number;
  /// Where the last frame put the command line, so the cursor can be placed on
  /// it without the caller having to work the layout out a second time.
  #bottomRow: number;
  #width: number;

  constructor(docs: Doc[]) {
    this.docs = docs.length > 0 ? docs : [new Doc("[No Name]", "")];
    this.splits = new Splits("w0");
    this.windows = new Map<string, number>();
    this.views = new Map<string, View>();
    this.panes = new Map<string, Pane>();
    this.current = "w0";
    this.vim = new Vim();
    this.command = new CommandLine();
    this.message = "";
    this.search = "";
    this.searchBack = false;
    this.running = true;
    this.theme = defaultTheme();
    this.showNumbers = true;
    this.relativeNumbers = false;
    this.shells = new Map<string, Shell>();
    this.explorer = new Explorer(".");
    this.onExplorer = false;
    this.shellCommand = "/bin/sh";
    this.context = new Menu([
      MenuItem.withHint("Split", "ctrl-w s"),
      MenuItem.withHint("Vertical split", "ctrl-w v"),
      MenuItem.withHint("Terminal", ":term"),
      MenuItem.separator(),
      MenuItem.withHint("Undo", "u"),
      MenuItem.withHint("Redo", "ctrl-r"),
      MenuItem.withHint("Yank line", "yy"),
      MenuItem.withHint("Put", "p"),
      MenuItem.separator(),
      MenuItem.withHint("Toggle tree", "ctrl-w e"),
      MenuItem.withHint("Close window", "ctrl-w c"),
    ]);
    this.#nextWindow = 1;
    this.#bottomRow = 0;
    this.#width = 80;
    this.read = (_path: string) => undefined;
    this.write = (_path: string, _text: string) => false;
    this.bar = new MenuBar(
      ["File", "Edit", "View", "Window"],
      [
        new Menu([
          MenuItem.withHint("Write", ":w"),
          MenuItem.withHint("Write and quit", ":wq"),
          MenuItem.separator(),
          MenuItem.withHint("Next buffer", ":bn"),
          MenuItem.withHint("Quit", ":q"),
        ]),
        new Menu([
          MenuItem.withHint("Undo", "u"),
          MenuItem.withHint("Redo", "ctrl-r"),
          MenuItem.separator(),
          MenuItem.withHint("Yank line", "yy"),
          MenuItem.withHint("Put", "p"),
        ]),
        new Menu([
          MenuItem.withHint("Line numbers", ":set nu"),
          MenuItem.withHint("Relative", ":set rnu"),
        ]),
        new Menu([
          MenuItem.withHint("Split", ":sp"),
          MenuItem.withHint("Vertical split", ":vs"),
          MenuItem.withHint("Close", ":q"),
          MenuItem.withHint("Balance", "ctrl-w ="),
        ]),
      ],
    );
    this.#attach("w0", 0);
  }

  #attach(id: string, doc: number): void {
    const d = this.docs[doc]!;
    const v = new View(d.buffer);
    const h = new Highlighter(languageOf(d.name) ?? Markdown);
    const p = new Pane(v, h);
    p.theme = this.theme;
    p.numbers = this.showNumbers;
    p.relative = this.relativeNumbers;
    this.windows.set(id, doc);
    this.views.set(id, v);
    this.panes.set(id, p);
  }

  get doc(): Doc {
    return this.docs[this.windows.get(this.current) ?? 0]!;
  }
  get view(): View {
    return this.views.get(this.current)!;
  }
  get pane(): Pane {
    return this.panes.get(this.current)!;
  }

  // -------------------------------------------------------------- input

  /// One key. The order is the whole of the design: a modal editor's `:` and
  /// its menu bar are two things that take the keyboard away from the modes,
  /// and which of them has it is a question only the program can answer.
  key(e: Event): boolean {
    if (!e.isKey) return false;
    if (this.context.open) {
      if (e.name === "enter") {
        const item = this.context.chosen;
        this.context.close();
        if (item !== undefined) this.#menuItem(item.label);
        return true;
      }
      if (this.context.onKey(e)) return true;
      this.context.close();
      return true;
    }
    if (this.bar.isOpen) {
      if (e.name === "enter") {
        const item = this.bar.menu?.chosen;
        this.bar.close();
        if (item !== undefined) this.#menuItem(item.label);
        return true;
      }
      if (this.bar.onKey(e)) return true;
    }
    if (this.vim.mode === Mode.command) {
      if (e.name === "escape") {
        this.command.close();
        this.vim.mode = Mode.normal;
        return true;
      }
      if (e.name === "enter") {
        const text = this.command.submit();
        this.vim.mode = Mode.normal;
        if (this.command.prompt === ":") this.#run(text);
        else this.#find(text, this.command.prompt === "?");
        return true;
      }
      return this.command.onKey(e);
    }
    if (e.binding === "alt-m") {
      this.bar.openAt(0);
      return true;
    }
    // `ctrl-w` before anything else that could swallow it, because it is what
    // gets the keyboard *out* of a terminal pane: every other key in one goes
    // to the child, so a window command that came after would be unreachable.
    if (e.binding === "ctrl-w") {
      this.#pendingWindow = true;
      return true;
    }
    if (this.#pendingWindow) {
      this.#pendingWindow = false;
      this.#window(e);
      return true;
    }
    if (this.onExplorer && this.explorer.visible) {
      const picked = this.explorer.onKey(e);
      if (picked !== "") {
        const text = this.read(picked);
        if (text === undefined) this.message = `cannot read "${picked}"`;
        else {
          this.open(picked, text);
          this.onExplorer = false;
        }
      }
      if (e.name === "escape") this.onExplorer = false;
      return true;
    }
    const shell = this.shells.get(this.current);
    if (shell !== undefined) return shell.key(e);
    if (this.vim.mode === Mode.normal && e.ch === "n" && this.search !== "") {
      this.#next(this.searchBack);
      return true;
    }
    if (this.vim.mode === Mode.normal && e.ch === "N" && this.search !== "") {
      this.#next(!this.searchBack);
      return true;
    }
    const used = this.vim.key(e, this.view);
    if (this.vim.wantsCommand !== "" || this.vim.mode === Mode.command) {
      const p = this.vim.wantsCommand;
      this.command.open(p === "/" || p === "?" ? p : ":", p === "/" || p === "?" ? "" : p);
      this.vim.wantsCommand = "";
    }
    if (this.vim.message !== "") {
      this.message = this.vim.message;
      this.vim.message = "";
    }
    return used;
  }

  #pendingWindow: boolean = false;
  /// Which separator the pointer took hold of, or -1. Held across the drag,
  /// because a drag reports where the pointer is and not what it started on.
  #dragging: number = -1;

  /// The `ctrl-w` family, which is the one place a key means a window and not
  /// a motion.
  #window(e: Event): void {
    const ch = e.ch;
    const v = this.view;
    const area = this.splits.area(this.current);
    const at = this.pane.body(area);
    const x = at.x + Math.max(0, v.col - v.scrollX);
    const y = at.y + Math.max(0, v.row - v.scrollY);
    if (ch === "h" || e.name === "left") {
      const to = this.splits.neighbour(this.current, Dir.left, x, y);
      // Nothing to the left of the leftmost window is the file tree, where
      // there is one. Vim's own `ctrl-w h` into a sidebar is the same rule.
      if (to === "" && this.explorer.visible) this.onExplorer = true;
      else this.#go(to);
    }
    else if (ch === "l" || e.name === "right") {
      if (this.onExplorer) this.onExplorer = false;
      else this.#go(this.splits.neighbour(this.current, Dir.right, x, y));
    }
    else if (ch === "k" || e.name === "up") this.#go(this.splits.neighbour(this.current, Dir.up, x, y));
    else if (ch === "j" || e.name === "down") this.#go(this.splits.neighbour(this.current, Dir.down, x, y));
    else if (ch === "w") this.#go(this.splits.next(this.current));
    else if (ch === "W" || ch === "p") this.#go(this.splits.prev(this.current));
    else if (ch === "s") this.split(true);
    else if (ch === "v") this.split(false);
    else if (ch === "c" || ch === "q") this.closeWindow();
    else if (ch === "o") this.splits.only(this.current);
    else if (ch === "=") this.splits.balance();
    else if (ch === "e") this.#toggleExplorer();
    else if (ch === "t") this.terminal(true);
    else if (ch === "+") this.splits.resize(this.current, true, 1);
    else if (ch === "-") this.splits.resize(this.current, true, -1);
    else if (ch === ">") this.splits.resize(this.current, false, 1);
    else if (ch === "<") this.splits.resize(this.current, false, -1);
  }

  #go(id: string): void {
    if (id !== "" && this.splits.has(id)) {
      this.current = id;
      this.onExplorer = false;
    }
  }

  #toggleExplorer(): void {
    this.explorer.toggle();
    this.onExplorer = this.explorer.visible;
  }

  /// A shell in a new window. What `:term` is.
  terminal(vertical: boolean): void {
    const id = `w${this.#nextWindow}`;
    this.#nextWindow++;
    if (!this.splits.split(this.current, vertical, id)) return;
    this.windows.set(id, this.windows.get(this.current) ?? 0);
    // Not started here. A split does not know how large its panes are until
    // the layout has run, so a child started now is told 1x1 and draws its
    // first prompt into a cell; `render` starts it with the size it can see.
    this.shells.set(id, new Shell(this.shellCommand));
    this.current = id;
    this.onExplorer = false;
  }

  /// Everything the children have written since the last frame. Answers
  /// whether anything changed, which is what lets a loop skip a frame.
  poll(): boolean {
    let changed = false;
    for (const shell of this.shells.values()) {
      if (shell.poll()) changed = true;
    }
    return changed;
  }

  mouse(e: Event): boolean {
    if (!e.isMouse) return false;
    // The context menu first, because it is drawn over everything and a click
    // that lands on it belongs to it whatever is underneath.
    if (this.context.open) {
      const chosen = this.context.onMouse(e);
      if (chosen !== undefined) {
        this.#menuItem(chosen.label);
        return true;
      }
      if (e.isPress || e.isHover) return true;
    }
    const picked = this.bar.onMouse(e);
    if (picked !== undefined) {
      this.#menuItem(picked.label);
      return true;
    }
    if (this.bar.isOpen) return true;

    // A separator taken hold of, and kept hold of: the drag reports where the
    // pointer is now, and which edge it started on is this and not geometry.
    if (e.isRelease) this.#dragging = -1;
    if (e.isDrag && this.#dragging >= 0) {
      this.splits.dragTo(this.#dragging, e.x, e.y);
      return true;
    }
    // The left button only: a right click on a separator is a menu and not a
    // drag, and nothing can be dragged with a button that has no drag.
    if (e.isPress && e.button === "left") {
      const seam = this.splits.separatorAt(e.x, e.y);
      if (seam >= 0) {
        this.#dragging = seam;
        return true;
      }
    }

    if (e.isPress && e.button === "right") {
      const under = this.splits.at(e.x, e.y);
      if (under !== "") this.current = under;
      this.context.openAt(e.x, e.y);
      return true;
    }

    const hit = this.splits.at(e.x, e.y);
    if (hit === "") return false;
    if (e.isPress) this.current = hit;
    const shell = this.shells.get(hit);
    if (shell !== undefined) {
      if (e.isWheel) shell.scroll(-e.wheel * 3);
      return true;
    }
    const p = this.panes.get(hit);
    if (p === undefined) return false;
    return p.onMouse(e, this.splits.area(hit));
  }

  #menuItem(label: string): void {
    if (label === "Write") this.#run("w");
    else if (label === "Write and quit") this.#run("wq");
    else if (label === "Quit") this.#run("q");
    else if (label === "Next buffer") this.#run("bn");
    else if (label === "Undo") this.doc.buffer.undoStep();
    else if (label === "Redo") this.doc.buffer.redoStep();
    else if (label === "Yank line") this.#run("y");
    else if (label === "Put") this.#run("put");
    else if (label === "Line numbers") this.#run("set nu");
    else if (label === "Relative") this.#run("set rnu");
    else if (label === "Split") this.split(true);
    else if (label === "Vertical split") this.split(false);
    else if (label === "Close") this.closeWindow();
    else if (label === "Balance") this.splits.balance();
    else if (label === "Terminal") this.terminal(true);
    else if (label === "Toggle tree") this.#toggleExplorer();
    else if (label === "Close window") this.closeWindow();
  }

  // ------------------------------------------------------------ windows

  split(vertical: boolean): void {
    const id = `w${this.#nextWindow}`;
    this.#nextWindow++;
    if (!this.splits.split(this.current, vertical, id)) return;
    this.#attach(id, this.windows.get(this.current) ?? 0);
    // The new window starts where the old one was looking, which is what
    // `:sp` does and what starting at the top of the file would not.
    const from = this.views.get(this.current)!;
    const to = this.views.get(id)!;
    to.row = from.row;
    to.col = from.col;
    to.scrollY = from.scrollY;
    this.current = id;
  }

  closeWindow(): void {
    if (this.splits.count <= 1) {
      this.running = false;
      return;
    }
    const gone = this.current;
    const next = this.splits.next(gone);
    if (!this.splits.close(gone)) return;
    const shell = this.shells.get(gone);
    if (shell !== undefined) {
      shell.close();
      this.shells.delete(gone);
    }
    this.windows.delete(gone);
    this.views.delete(gone);
    this.panes.delete(gone);
    this.current = this.splits.has(next) ? next : this.splits.windows[0]!;
  }

  /// A document shown in the current window, opened if it is not already one.
  open(name: string, text: string): void {
    let at = -1;
    for (let i = 0; i < this.docs.length; i++) if (this.docs[i]!.name === name) at = i;
    if (at < 0) {
      this.docs.push(new Doc(name, text));
      at = this.docs.length - 1;
    }
    this.#attach(this.current, at);
  }

  // ----------------------------------------------------------- searching

  #find(pattern: string, back: boolean): void {
    if (pattern !== "") {
      this.search = pattern;
      this.searchBack = back;
    }
    this.#next(back);
  }

  /// A literal search and not a pattern, which is a gap and not a decision: a
  /// pattern built at run time is one this compiler cannot compile, so a
  /// regular expression here would have to be interpreted and there is no
  /// interpreter. `NEXT-TUI.md` says what it would take.
  #next(back: boolean): void {
    const b = this.doc.buffer;
    const v = this.view;
    const n = b.rows;
    if (this.search === "") return;
    for (let k = 1; k <= n; k++) {
      const row = ((back ? v.row - k : v.row + k) % n + n) % n;
      const at = back ? b.line(row).lastIndexOf(this.search) : b.line(row).indexOf(this.search);
      if (at >= 0) {
        v.row = row;
        v.col = countCells(b.line(row).slice(0, at));
        v.focus();
        this.message = "";
        return;
      }
    }
    // The line the cursor is already on, after the cursor.
    const here = b.line(v.row).indexOf(this.search, 0);
    if (here >= 0) {
      v.col = countCells(b.line(v.row).slice(0, here));
      v.focus();
      return;
    }
    this.message = `not found: ${this.search}`;
  }

  // ----------------------------------------------------------- commands

  /// The `:` line. Everything a program can be asked to do that is not a
  /// keystroke.
  #run(line: string): void {
    const text = line.trim();
    if (text === "") return;
    const force = text.endsWith("!");
    const body = force ? text.slice(0, text.length - 1) : text;
    const space = body.indexOf(" ");
    const verb = space < 0 ? body : body.slice(0, space);
    const rest = space < 0 ? "" : body.slice(space + 1).trim();
    const b = this.doc.buffer;

    if (verb !== "" && verb.charCodeAt(0) >= 48 && verb.charCodeAt(0) <= 57) {
      const row = Math.max(0, Math.min(b.rows - 1, Number(verb) - 1));
      this.view.row = row;
      this.view.col = 0;
      this.view.focus();
      return;
    }
    if (verb === "w" || verb === "write" || verb === "wq" || verb === "x") {
      const name = rest === "" ? this.doc.name : rest;
      if (this.write(name, b.value)) {
        this.doc.name = name;
        this.doc.marksaved();
        this.message = `"${name}" written`;
        if (verb === "wq" || verb === "x") this.closeWindow();
      } else {
        this.message = `cannot write "${name}"`;
      }
      return;
    }
    if (verb === "q" || verb === "quit") {
      if (this.doc.modified && !force && this.#lastWindowOn(this.doc)) {
        this.message = "no write since last change (add ! to override)";
        return;
      }
      this.closeWindow();
      return;
    }
    if (verb === "qa" || verb === "qall") {
      this.running = false;
      return;
    }
    if (verb === "e" || verb === "edit") {
      if (rest === "") {
        this.message = "which file?";
        return;
      }
      const got = this.read(rest);
      if (got === undefined) {
        this.message = `cannot read "${rest}"`;
        return;
      }
      this.open(rest, got);
      this.message = `"${rest}" ${this.doc.buffer.rows} lines`;
      return;
    }
    if (verb === "sp" || verb === "split" || verb === "vs" || verb === "vsplit") {
      this.split(verb === "sp" || verb === "split");
      if (rest !== "") {
        const got = this.read(rest);
        if (got !== undefined) this.open(rest, got);
        else this.message = `cannot read "${rest}"`;
      }
      return;
    }
    if (verb === "bn" || verb === "bnext" || verb === "bp" || verb === "bprev") {
      const at = this.windows.get(this.current) ?? 0;
      const by = verb.startsWith("bn") ? 1 : -1;
      this.#attach(this.current, (at + by + this.docs.length) % this.docs.length);
      this.message = this.doc.name;
      return;
    }
    if (verb === "ls" || verb === "buffers") {
      const names: string[] = [];
      for (let i = 0; i < this.docs.length; i++) {
        names.push(`${i + 1}${this.docs[i]!.modified ? "+" : " "} ${this.docs[i]!.name}`);
      }
      this.message = names.join("  ");
      return;
    }
    if (verb === "set") {
      this.#set(rest);
      return;
    }
    if (verb === "term" || verb === "terminal" || verb === "vterm") {
      this.terminal(verb !== "vterm");
      return;
    }
    if (verb === "Ex" || verb === "Explore" || verb === "tree") {
      this.#toggleExplorer();
      return;
    }
    if (verb === "noh" || verb === "nohlsearch") {
      this.search = "";
      this.message = "";
      return;
    }
    if (verb === "reg" || verb === "registers") {
      const parts: string[] = [];
      for (const name of this.vim.registers.names) {
        parts.push(`"${name} ${JSON.stringify(this.vim.registers.get(name))}`);
      }
      this.message = parts.join("  ");
      return;
    }
    if (verb === "s" || verb === "%s" || body.startsWith("%s") || body.startsWith("s/")) {
      this.#substitute(body);
      return;
    }
    this.message = `not an editor command: ${verb}`;
  }

  #lastWindowOn(doc: Doc): boolean {
    let n = 0;
    for (const id of this.splits.windows) {
      if (this.docs[this.windows.get(id) ?? 0] === doc) n++;
    }
    return n <= 1;
  }

  #set(what: string): void {
    const on = !what.startsWith("no");
    const name = on ? what : what.slice(2);
    if (name === "nu" || name === "number") this.showNumbers = on;
    else if (name === "rnu" || name === "relativenumber") this.relativeNumbers = on;
    else {
      this.message = `unknown option: ${what}`;
      return;
    }
    for (const p of this.panes.values()) {
      p.numbers = this.showNumbers;
      p.relative = this.relativeNumbers;
    }
  }

  /// `:s/old/new/` and `:%s/old/new/g`, over literal text.
  #substitute(body: string): void {
    const all = body.startsWith("%");
    const rule = all ? body.slice(1) : body;
    if (!rule.startsWith("s") || rule.length < 2) return;
    const sep = rule[1]!;
    const parts = rule.slice(2).split(sep);
    if (parts.length < 2) {
      this.message = "usage: :s/old/new/";
      return;
    }
    const from = parts[0]!;
    const to = parts[1]!;
    const flags = parts.length > 2 ? parts[2]! : "";
    const every = flags.includes("g");
    if (from === "") return;
    const b = this.doc.buffer;
    const first = all ? 0 : this.view.row;
    const last = all ? b.rows - 1 : this.view.row;
    let hits = 0;
    let lines = 0;
    b.undo.begin();
    for (let row = first; row <= last && row < b.rows; row++) {
      const line = b.line(row);
      const next = every ? line.split(from).join(to) : replaceFirst(line, from, to);
      if (next === line) continue;
      hits += every ? line.split(from).length - 1 : 1;
      lines++;
      b.replace(row, 0, row, b.columns(row), next);
    }
    b.undo.commit();
    this.view.row = Math.min(this.view.row, b.rows - 1);
    this.view.col = 0;
    this.view.focus();
    this.message = hits === 0 ? `not found: ${from}` : `${hits} substitutions on ${lines} lines`;
  }

  // ------------------------------------------------------------ drawing

  render(s: Surface): void {
    const area = s.area;
    if (area.h < 3) return;
    const barArea = new Rect(area.x, area.y, area.w, 1);
    const bottom = new Rect(area.x, area.bottom - 1, area.w, 1);
    const body = new Rect(area.x, area.y + 1, area.w, area.h - 2);
    this.#bottomRow = bottom.y;
    this.#width = area.w;

    let rest = body;
    if (this.explorer.visible) {
      const w = Math.min(this.explorer.width, Math.max(10, Math.floor(area.w / 3)));
      this.explorer.render(s.sub(new Rect(body.x, body.y, w, body.h)), this.onExplorer);
      rest = new Rect(body.x + w, body.y, Math.max(0, body.w - w), body.h);
    }
    this.splits.layout(rest);
    for (const gap of this.splits.separators) {
      s.sub(gap).fill(gap.w === 1 ? "│" : "─", Style.fore(Color.darkGrey));
    }
    for (const id of this.splits.windows) {
      const at = this.splits.area(id);
      const focused = id === this.current && !this.onExplorer;
      const text = new Rect(at.x, at.y, at.w, Math.max(0, at.h - 1));
      // The shell first: a window showing a child has no `Pane` at all, and
      // looking one up before asking would skip the window entirely.
      const shell = this.shells.get(id);
      if (shell !== undefined) {
        const rows = Math.max(1, text.h);
        const cols = Math.max(1, text.w);
        if (shell.fd < 0) {
          if (!shell.start(this.shellCommand, [], rows, cols)) {
            this.message = `cannot start ${this.shellCommand}`;
            this.shells.delete(id);
            continue;
          }
        }
        shell.resize(rows, cols);
        shell.render(s.sub(text));
        this.#shellStatus(s.sub(new Rect(at.x, at.bottom - 1, at.w, 1)), shell, focused);
        continue;
      }
      const pane = this.panes.get(id);
      if (pane === undefined) continue;
      const want = focused ? this.vim.scrollWanted : "";
      if (want !== "") {
        pane.place(want, text);
        this.vim.scrollWanted = "";
      }
      pane.render(s.sub(text), focused, this.vim.mode);
      this.#status(s.sub(new Rect(at.x, at.bottom - 1, at.w, 1)), id, focused);
    }

    // After every window, because two of them can be on one document and both
    // have to see where it changed before the mark is cleared.
    for (let i = 0; i < this.docs.length; i++) this.docs[i]!.buffer.clearDirty();

    this.bar.render(s.sub(barArea));
    this.#bottom(s.sub(bottom));
    this.bar.renderMenu(s);
    // Last of all, over both: what is on top is what was drawn over what is
    // beneath it, and a context menu is on top of everything by definition.
    this.context.render(s);
  }

  #status(s: Surface, id: string, focused: boolean): void {
    const doc = this.docs[this.windows.get(id) ?? 0]!;
    const v = this.views.get(id)!;
    const style = focused
      ? Style.fore(Color.black).on(Color.cyan)
      : Style.fore(Color.grey).on(Color.darkGrey);
    s.fill(" ", style);
    const left = ` ${doc.name}${doc.modified ? " [+]" : ""}`;
    const lang = this.panes.get(id)!.highlighter.language.name;
    const right = `${lang}  ${v.row + 1}:${v.col + 1}  ${percent(v.row, doc.buffer.rows)} `;
    s.textIn(0, 0, s.area.w, left, style);
    const w = widthOf(right);
    if (w + widthOf(left) < s.area.w) s.textIn(s.area.w - w, 0, w, right, style);
  }

  #shellStatus(s: Surface, shell: Shell, focused: boolean): void {
    const style = focused
      ? Style.fore(Color.black).on(Color.green)
      : Style.fore(Color.grey).on(Color.darkGrey);
    s.fill(" ", style);
    const title = shell.screen.title === "" ? shell.name : shell.screen.title;
    s.textIn(0, 0, s.area.w, ` ${title}${shell.running ? "" : " [exited]"}`, style);
    const right = `terminal  ${shell.screen.cols}x${shell.screen.rows} `;
    const w = widthOf(right);
    if (w + 2 < s.area.w) s.textIn(s.area.w - w, 0, w, right, style);
  }

  #bottom(s: Surface): void {
    if (this.vim.mode === Mode.command && this.command.active) {
      this.command.render(s);
      return;
    }
    const mode = modeName(this.vim.mode);
    const style =
      this.vim.mode === Mode.insert
        ? Style.fore(Color.green).bold()
        : this.vim.mode === Mode.visual || this.vim.mode === Mode.visualLine
          ? Style.fore(Color.magenta).bold()
          : Style.fore(Color.cyan).bold();
    let x = s.text(0, 0, ` ${mode} `, style);
    x += s.text(x, 0, ` ${this.message}`, Style.fore(Color.grey));
    // What has been typed and not yet resolved, which is the only feedback a
    // modal editor gives that a key was seen at all.
    if (this.vim.typed !== "") {
      const w = widthOf(this.vim.typed);
      s.textIn(s.area.w - w - 1, 0, w, this.vim.typed, Style.fore(Color.yellow));
    }
  }

  /// What shape the terminal's own cursor should be.
  ///
  /// The shape is how a person tells insert from normal without reading the
  /// status line, and it is the one piece of feedback that is where they are
  /// already looking. Vim's own three: a bar while inserting, an underline
  /// while replacing, a block otherwise.
  get cursorShape(): "bar" | "block" | "underline" {
    if (this.vim.mode === Mode.insert) return "bar";
    if (this.vim.mode === Mode.replace) return "underline";
    if (this.vim.mode === Mode.command) return "bar";
    return "block";
  }

  /// Where the terminal's own cursor belongs, or -1 across.
  cursorAt(): number[] {
    if (this.vim.mode === Mode.command && this.command.active) {
      // The `:` line, which is the one place the cursor is not in a window.
      return this.command.cursorAt(new Rect(0, this.#bottomRow, this.#width, 1));
    }
    const shell = this.shells.get(this.current);
    if (shell !== undefined && !this.onExplorer) {
      const at = this.splits.area(this.current);
      return shell.screen.cursorAt(new Rect(at.x, at.y, at.w, Math.max(0, at.h - 1)), shell.back);
    }
    if (this.vim.mode !== Mode.insert && this.vim.mode !== Mode.replace) return [-1, -1];
    const at = this.splits.area(this.current);
    const pane = this.pane;
    return this.view.cursorAt(pane.body(new Rect(at.x, at.y, at.w, Math.max(0, at.h - 1))));
  }
}

function percent(row: number, rows: number): string {
  if (rows <= 1) return "All";
  return `${Math.floor((row * 100) / (rows - 1))}%`;
}

function replaceFirst(line: string, from: string, to: string): string {
  const at = line.indexOf(from);
  if (at < 0) return line;
  return line.slice(0, at) + to + line.slice(at + from.length);
}

// ------------------------------------------------------------------ shell

/// A child on a pseudoterminal, and the screen its bytes are parsed onto.
///
/// The two halves are `ferrits:pty`, which is C because a controlling terminal
/// has to be, and `vt.ts`, which is TypeScript because it is a loop over a
/// grid. Nothing here is a widget: it is polled between frames and drawn like
/// anything else.
export class Shell {
  screen: VtScreen;
  fd: number;
  pid: number;
  running: boolean;
  /// How many scrollback lines are showing above the live screen.
  back: number;
  /// The command it was started with, for a status line to name.
  name: string;
  #seen: number;

  constructor(name: string) {
    this.screen = new VtScreen(80, 24);
    this.fd = -1;
    this.pid = -1;
    this.running = false;
    this.back = 0;
    this.name = name;
    this.#seen = 0;
  }

  start(cmd: string, args: string[], rows: number, cols: number): boolean {
    this.screen.resize(cols, rows);
    const s = pty.open(cmd, args, rows, cols);
    this.fd = s.fd;
    this.pid = s.pid;
    this.running = this.fd > 0;
    return this.running;
  }

  /// Whatever arrived, applied. Answers whether the screen changed, which is
  /// what lets a loop skip a frame nothing happened in.
  poll(): boolean {
    if (!this.running) return false;
    let changed = false;
    // Several reads a frame, because one read is one buffer and a build
    // scrolling past fills more than that between two frames.
    for (let k = 0; k < 8; k++) {
      const chunk = pty.read(this.fd);
      if (chunk === "") break;
      this.screen.write(chunk);
      changed = true;
    }
    const reply = this.screen.takeReply();
    if (reply !== "") pty.write(this.fd, reply);
    if (!pty.alive(this.pid)) {
      this.running = false;
      changed = true;
    }
    if (this.screen.version !== this.#seen) {
      this.#seen = this.screen.version;
      changed = true;
    }
    return changed;
  }

  send(text: string): void {
    if (this.running) pty.write(this.fd, text);
  }

  /// A key, as the bytes a child expects. Answers whether it was sent.
  key(e: Event): boolean {
    if (!this.running) return false;
    const bytes = keyBytes(e, false);
    if (bytes === "") return false;
    // Typing puts the view back at the bottom, which is what every terminal
    // does and what leaving it scrolled up would not.
    this.back = 0;
    this.send(bytes);
    return true;
  }

  scroll(by: number): void {
    this.back = Math.max(0, Math.min(this.screen.scrollback.length, this.back + by));
  }

  resize(rows: number, cols: number): void {
    if (rows === this.screen.rows && cols === this.screen.cols) return;
    this.screen.resize(cols, rows);
    if (this.running) pty.resize(this.fd, rows, cols);
  }

  close(): void {
    if (this.fd > 0) pty.close(this.fd, this.pid);
    this.fd = -1;
    this.running = false;
  }

  render(s: Surface): void {
    this.screen.render(s, this.back);
    if (!this.running) {
      const note = "[process exited]";
      const y = Math.min(s.area.h - 1, this.screen.cursorY + 1);
      s.textIn(0, y, s.area.w, note, Style.fore(Color.grey));
    }
  }
}

// --------------------------------------------------------------- explorer

/// A file tree beside the editor.
///
/// It knows nothing about `node:fs` either: `list` and `isDir` are the
/// program's, which is what lets a scene drive it over a directory that was
/// never on a disk and what keeps `lib/@ferrits/tui/` free of an import it has no
/// business having.
export class Explorer {
  tree: Tree;
  /// Cells wide when it is showing.
  width: number;
  visible: boolean;
  root: string;
  list: (path: string) => string[];
  isDir: (path: string) => boolean;

  constructor(root: string) {
    this.root = root;
    this.width = 30;
    this.visible = false;
    this.list = (_p: string) => [];
    this.isDir = (_p: string) => false;
    const node = TreeNode.branch(basename(root), root);
    this.tree = new Tree(node);
    this.tree.load = (n: TreeNode) => this.#children(n);
    this.tree.icons = Icons.ascii();
  }

  /// Nerd Font glyphs, for a terminal that has the font. Off by default: a
  /// terminal without it draws a replacement box for every icon, which is
  /// worse than no icon at all.
  useNerdFont(on: boolean): void {
    this.tree.icons = on ? Icons.nerd() : Icons.ascii();
    this.tree.touch();
  }

  #children(node: TreeNode): TreeNode[] {
    const names = this.list(node.key);
    const dirs: TreeNode[] = [];
    const files: TreeNode[] = [];
    for (let i = 0; i < names.length; i++) {
      const name = names[i]!;
      const path = node.key === "" ? name : `${node.key}/${name}`;
      if (this.isDir(path)) dirs.push(TreeNode.branch(name, path));
      else files.push(TreeNode.leaf(name, path));
    }
    // Directories first and each half in name order, which is what every file
    // tree does and what the order a directory happens to be stored in is not.
    dirs.sort((a, b) => (a.label < b.label ? -1 : a.label > b.label ? 1 : 0));
    files.sort((a, b) => (a.label < b.label ? -1 : a.label > b.label ? 1 : 0));
    return dirs.concat(files);
  }

  open(): void {
    this.visible = true;
    if (!this.tree.root.expanded) this.tree.expand(this.tree.root);
  }

  toggle(): void {
    this.visible = !this.visible;
    if (this.visible && !this.tree.root.expanded) this.tree.expand(this.tree.root);
  }

  /// The file a keystroke chose, or the empty string. `enter` on a directory
  /// opens it and answers nothing, which is why this is one method and not a
  /// boolean plus a getter.
  onKey(e: Event): string {
    if (!e.isKey) return "";
    if (e.name === "enter" || e.name === "space") {
      const at = this.tree.current;
      if (at === undefined) return "";
      if (at.branch) {
        this.tree.toggle(at);
        return "";
      }
      return at.key;
    }
    this.tree.onKey(e);
    return "";
  }

  render(s: Surface, focused: boolean): void {
    const block = Block.bordered()
      .withSet(BorderSet.rounded())
      .withTitle(` ${basename(this.root)} `)
      .withBorderStyle(focused ? Style.fore(Color.cyan) : Style.fore(Color.darkGrey));
    block.render(s);
    this.tree.render(s.sub(block.inner(s.area)));
  }
}

function basename(path: string): string {
  const at = path.lastIndexOf("/");
  return at < 0 ? path : path.slice(at + 1);
}
