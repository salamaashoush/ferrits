// Modal editing, and the pane that draws it.
//
// `tsllvm:tui/editor`, which is a surface of its own rather than more of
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
import { graphemes } from "tsllvm:tui";
import { Rect } from "./geometry.ts";
import { Color, Style } from "./style.ts";
import { Surface, Event } from "./surface.ts";
import { TextBuffer, View } from "./rope.ts";
import { Highlighter, Theme, defaultTheme, paint } from "./syntax.ts";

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
