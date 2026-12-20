// A terminal inside a terminal: the bytes a child writes, as cells.
//
// This is the half of a terminal pane that is not the pseudoterminal.
// `ferrits:pty` hands over what the child wrote; what that *means* is a state
// machine over escape sequences, and it is here rather than in C for the same
// reason the widgets are: it is a hot loop over a grid the program owns, and
// compiled with the program it is monomorphic classes with no call boundary in
// the middle of it.
//
// **Nothing here opens a pseudoterminal.** It is given bytes and answers a
// grid, which is what makes it testable: a scene feeding it a fixed string
// records the same frame every time, and a scene that spawned a shell would
// record that shell's prompt, that machine's hostname and whatever the timing
// was that day.
//
// **The grid is three arrays and not a grid of objects.** Eighty by twenty-four
// is 1,920 cells and a cell per object is 1,920 allocations that a resize
// throws away; the character, the foreground and the background are three
// parallel arrays indexed by `y * cols + x`.
import { widthOf } from "ferrits:tui";
import { Rect } from "./geometry.ts";
import { Style, rgb } from "./style.ts";
import { Surface, Event } from "./surface.ts";

const S_GROUND = 0;
const S_ESC = 1;
const S_CSI = 2;
const S_OSC = 3;
const S_DCS = 4;
const S_CHARSET = 5;

/// The style bits, which sit above the 24 bits of colour in the same number.
/// The same numbers `ferrits:tui` uses; not imported, so this file can be read
/// without the terminal's own table beside it.
const A_BOLD = 0x0100_0000;
const A_UNDERLINE = 0x0200_0000;
const A_REVERSE = 0x0400_0000;
const A_ITALIC = 0x0800_0000;
const A_BLINK = 0x1000_0000;
const A_DIM = 0x8000_0000;
const A_STRIKE = 0x1_0000_0000;

/// The 16 ANSI colours as RGB, because the output mode is truecolor and an
/// index in the low bits would be a dark red.
const ANSI: number[] = [
  rgb(0x1e, 0x22, 0x2a), rgb(0xe0, 0x6c, 0x75), rgb(0x98, 0xc3, 0x79), rgb(0xe5, 0xc0, 0x7b),
  rgb(0x61, 0xaf, 0xef), rgb(0xc6, 0x78, 0xdd), rgb(0x56, 0xb6, 0xc2), rgb(0xab, 0xb2, 0xbf),
  rgb(0x5c, 0x63, 0x70), rgb(0xe0, 0x6c, 0x75), rgb(0x98, 0xc3, 0x79), rgb(0xe5, 0xc0, 0x7b),
  rgb(0x61, 0xaf, 0xef), rgb(0xc6, 0x78, 0xdd), rgb(0x56, 0xb6, 0xc2), rgb(0xff, 0xff, 0xff),
];

const CUBE = [0, 95, 135, 175, 215, 255];

/// One of the 256 indexed colours as RGB.
function indexed(n: number): number {
  if (n < 16) return ANSI[n] ?? 0;
  if (n < 232) {
    const i = n - 16;
    return rgb(
      CUBE[Math.floor(i / 36) % 6] ?? 0,
      CUBE[Math.floor(i / 6) % 6] ?? 0,
      CUBE[i % 6] ?? 0,
    );
  }
  const g = 8 + (n - 232) * 10;
  return rgb(g, g, g);
}

/// A grid of cells, and the escape parser that writes into it.
export class VtScreen {
  cols: number;
  rows: number;
  /// One entry per cell. The empty string is the right half of a wide glyph,
  /// which is drawn by the cell before it and must not be drawn again.
  chars: string[];
  fg: number[];
  bg: number[];

  cursorX: number;
  cursorY: number;
  cursorVisible: boolean;
  /// Whether the next character wraps. Set when the cursor is written past the
  /// last column, which is not the same as being *in* it: `printf 'x%80s'`
  /// leaves the cursor on the last column and does not scroll until one more
  /// character arrives.
  #wrapNext: boolean;

  /// The scroll region, `DECSTBM`. Everything a full-screen program does to
  /// keep a status line still is this.
  top: number;
  bottom: number;

  /// What the child asked to be called.
  title: string;
  /// What has to be written back to the child: a cursor report, a device
  /// attribute answer. A terminal that never replies hangs anything that asks.
  reply: string;
  /// Whether the child asked for mouse reports, and in which encoding, so a
  /// pane can forward clicks to it rather than eating them.
  mouse: boolean;
  bracketedPaste: boolean;
  /// Lines that have scrolled off the top, oldest first, capped.
  scrollback: string[][];
  scrollbackFg: number[][];
  scrollbackBg: number[][];
  scrollbackLimit: number;

  #state: number;
  #params: number[];
  #param: number;
  #hasParam: boolean;
  #private: string;
  #osc: string;
  #fg: number;
  #bg: number;
  #attrs: number;
  #savedX: number;
  #savedY: number;
  #savedFg: number;
  #savedBg: number;
  #savedAttrs: number;
  /// The main grid, kept while the alternate one is in use.
  #altChars: string[];
  #altFg: number[];
  #altBg: number[];
  #alt: boolean;
  #altX: number;
  #altY: number;
  /// Bumped by anything that changes a cell, so a pane can tell a frame that
  /// needs drawing from one that does not.
  #version: number;
  /// A partial UTF-8 sequence cannot arrive here -- `ts_pty_read` carries it --
  /// but a partial *escape* sequence can, and it is held in the state above.
  #wideCarry: string;

  constructor(cols: number, rows: number) {
    this.cols = Math.max(1, cols);
    this.rows = Math.max(1, rows);
    this.chars = [];
    this.fg = [];
    this.bg = [];
    this.cursorX = 0;
    this.cursorY = 0;
    this.cursorVisible = true;
    this.#wrapNext = false;
    this.top = 0;
    this.bottom = this.rows - 1;
    this.title = "";
    this.reply = "";
    this.mouse = false;
    this.bracketedPaste = false;
    this.scrollback = [];
    this.scrollbackFg = [];
    this.scrollbackBg = [];
    this.scrollbackLimit = 1000;
    this.#state = S_GROUND;
    this.#params = [];
    this.#param = 0;
    this.#hasParam = false;
    this.#private = "";
    this.#osc = "";
    this.#fg = 0;
    this.#bg = 0;
    this.#attrs = 0;
    this.#savedX = 0;
    this.#savedY = 0;
    this.#savedFg = 0;
    this.#savedBg = 0;
    this.#savedAttrs = 0;
    this.#altChars = [];
    this.#altFg = [];
    this.#altBg = [];
    this.#alt = false;
    this.#altX = 0;
    this.#altY = 0;
    this.#version = 0;
    this.#wideCarry = "";
    this.#blank();
  }

  get version(): number {
    return this.#version;
  }

  get onAlternate(): boolean {
    return this.#alt;
  }

  #blank(): void {
    const n = this.cols * this.rows;
    this.chars = [];
    this.fg = [];
    this.bg = [];
    for (let i = 0; i < n; i++) {
      this.chars.push(" ");
      this.fg.push(0);
      this.bg.push(0);
    }
    this.#version++;
  }

  /// A new size, keeping what fits.
  ///
  /// The top of the screen and not the bottom: a shell that has scrolled has
  /// its prompt at the bottom, and keeping the top would throw away the only
  /// part anybody is looking at.
  resize(cols: number, rows: number): void {
    const c = Math.max(1, cols);
    const r = Math.max(1, rows);
    if (c === this.cols && r === this.rows) return;
    const chars: string[] = [];
    const fg: number[] = [];
    const bg: number[] = [];
    const keepFrom = Math.max(0, this.rows - r);
    for (let y = 0; y < r; y++) {
      for (let x = 0; x < c; x++) {
        const oy = y + keepFrom;
        const inside = oy < this.rows && x < this.cols;
        chars.push(inside ? this.chars[oy * this.cols + x]! : " ");
        fg.push(inside ? this.fg[oy * this.cols + x]! : 0);
        bg.push(inside ? this.bg[oy * this.cols + x]! : 0);
      }
    }
    this.cols = c;
    this.rows = r;
    this.chars = chars;
    this.fg = fg;
    this.bg = bg;
    this.cursorY = Math.max(0, Math.min(r - 1, this.cursorY - keepFrom));
    this.cursorX = Math.max(0, Math.min(c - 1, this.cursorX));
    this.top = 0;
    this.bottom = r - 1;
    this.#version++;
  }

  // ------------------------------------------------------------- the cells

  cell(x: number, y: number): string {
    if (x < 0 || y < 0 || x >= this.cols || y >= this.rows) return " ";
    return this.chars[y * this.cols + x]!;
  }

  #put(x: number, y: number, ch: string, fg: number, bg: number): void {
    if (x < 0 || y < 0 || x >= this.cols || y >= this.rows) return;
    const at = y * this.cols + x;
    this.chars[at] = ch;
    this.fg[at] = fg;
    this.bg[at] = bg;
  }

  #eraseCell(at: number): void {
    this.chars[at] = " ";
    this.fg[at] = 0;
    this.bg[at] = this.#bg;
  }

  // ----------------------------------------------------------- the parser

  /// Bytes from the child, applied.
  write(data: string): void {
    if (data === "") return;
    this.#version++;
    const s = this.#wideCarry + data;
    this.#wideCarry = "";
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (this.#state === S_GROUND) {
        i = this.#ground(s, i, c);
        continue;
      }
      if (this.#state === S_ESC) {
        this.#escape(s, i);
        continue;
      }
      if (this.#state === S_CSI) {
        this.#csi(c);
        continue;
      }
      if (this.#state === S_OSC) {
        // Ends at BEL or at ST, which is ESC \.
        if (c === 7) {
          this.#endOsc();
        } else if (c === 27 && s.charCodeAt(i + 1) === 92) {
          this.#endOsc();
          i++;
        } else {
          this.#osc += s[i]!;
        }
        continue;
      }
      if (this.#state === S_DCS) {
        if (c === 27 && s.charCodeAt(i + 1) === 92) {
          this.#state = S_GROUND;
          i++;
        }
        continue;
      }
      if (this.#state === S_CHARSET) {
        // `ESC ( B` and its kin: one byte, and this terminal draws UTF-8
        // whatever it says.
        this.#state = S_GROUND;
      }
    }
  }

  /// A printable run, or a C0 control. Answers the index to carry on from.
  #ground(s: string, i: number, c: number): number {
    if (c === 27) {
      this.#state = S_ESC;
      return i;
    }
    if (c < 32) {
      if (c === 10 || c === 11 || c === 12) this.#lineFeed();
      else if (c === 13) {
        this.cursorX = 0;
        this.#wrapNext = false;
      } else if (c === 8) {
        if (this.cursorX > 0) this.cursorX--;
        this.#wrapNext = false;
      } else if (c === 9) {
        const to = Math.min(this.cols - 1, (Math.floor(this.cursorX / 8) + 1) * 8);
        this.cursorX = to;
      }
      // BEL, SO and SI are read and mean nothing here.
      return i;
    }
    if (c === 127) return i;

    // A run of printable characters, written in one pass rather than one call
    // per character: `ls` of a large directory is mostly this.
    let at = i;
    while (at < s.length) {
      const n = s.charCodeAt(at);
      if (n < 32 || n === 127 || n === 27) break;
      at++;
    }
    // A surrogate pair must not be split by the run's end.
    const run = s.slice(i, at);
    this.#print(run);
    return at - 1;
  }

  #print(run: string): void {
    // Cluster by cluster, because a wide glyph takes two cells and a combining
    // mark takes none: the walk is `widthOf` on each piece, which is the walk
    // that draws.
    let i = 0;
    while (i < run.length) {
      let end = i + 1;
      // A surrogate pair is one character; anything combining that follows it
      // belongs to the same cell.
      const code = run.codePointAt(i) ?? 0;
      if (code > 0xffff) end = i + 2;
      while (end < run.length) {
        const next = run.codePointAt(end) ?? 0;
        if (!combining(next)) break;
        end += next > 0xffff ? 2 : 1;
      }
      const ch = run.slice(i, end);
      i = end;
      const w = widthOf(ch);
      if (w === 0) {
        // A combining mark with nothing to combine with; it joined the cell
        // before it above, so there is nothing left to do.
        continue;
      }
      if (this.#wrapNext || this.cursorX + w > this.cols) {
        this.cursorX = 0;
        this.#lineFeed();
        this.#wrapNext = false;
      }
      const fg = this.#fg + this.#attrs;
      this.#put(this.cursorX, this.cursorY, ch, fg, this.#bg);
      if (w === 2) this.#put(this.cursorX + 1, this.cursorY, "", fg, this.#bg);
      this.cursorX += w;
      if (this.cursorX >= this.cols) {
        this.cursorX = this.cols - 1;
        this.#wrapNext = true;
      }
    }
  }

  #escape(s: string, i: number): void {
    const ch = s[i]!;
    if (ch === "[") {
      this.#state = S_CSI;
      this.#params = [];
      this.#param = 0;
      this.#hasParam = false;
      this.#private = "";
      return;
    }
    if (ch === "]") {
      this.#state = S_OSC;
      this.#osc = "";
      return;
    }
    if (ch === "P" || ch === "X" || ch === "^" || ch === "_") {
      this.#state = S_DCS;
      return;
    }
    if (ch === "(" || ch === ")" || ch === "*" || ch === "+") {
      this.#state = S_CHARSET;
      return;
    }
    this.#state = S_GROUND;
    if (ch === "7") {
      this.#save();
    } else if (ch === "8") {
      this.#restore();
    } else if (ch === "M") {
      this.#reverseIndex();
    } else if (ch === "D") {
      this.#lineFeed();
    } else if (ch === "E") {
      this.cursorX = 0;
      this.#lineFeed();
    } else if (ch === "c") {
      this.#reset();
    }
    // `=` and `>` are the keypad modes, which change what the *keyboard*
    // sends and nothing about the screen.
  }

  #csi(c: number): void {
    // Parameters, then intermediates, then one final byte.
    if (c >= 48 && c <= 57) {
      this.#param = this.#param * 10 + (c - 48);
      this.#hasParam = true;
      return;
    }
    if (c === 59) {
      this.#params.push(this.#hasParam ? this.#param : 0);
      this.#param = 0;
      this.#hasParam = false;
      return;
    }
    if (c === 63 || c === 60 || c === 61 || c === 62) {
      this.#private = String.fromCharCode(c);
      return;
    }
    if (c >= 32 && c <= 47) return;
    if (this.#hasParam) this.#params.push(this.#param);
    this.#param = 0;
    this.#hasParam = false;
    this.#state = S_GROUND;
    this.#apply(String.fromCharCode(c));
  }

  #at(i: number, fallback: number): number {
    const v = this.#params[i];
    return v === undefined || v === 0 ? fallback : v;
  }

  #apply(final: string): void {
    const p = this.#params;
    if (final === "m") {
      this.#sgr();
      return;
    }
    if (final === "A") {
      this.cursorY = Math.max(this.top, this.cursorY - this.#at(0, 1));
      this.#wrapNext = false;
      return;
    }
    if (final === "B") {
      this.cursorY = Math.min(this.bottom, this.cursorY + this.#at(0, 1));
      this.#wrapNext = false;
      return;
    }
    if (final === "C") {
      this.cursorX = Math.min(this.cols - 1, this.cursorX + this.#at(0, 1));
      this.#wrapNext = false;
      return;
    }
    if (final === "D") {
      this.cursorX = Math.max(0, this.cursorX - this.#at(0, 1));
      this.#wrapNext = false;
      return;
    }
    if (final === "E") {
      this.cursorY = Math.min(this.bottom, this.cursorY + this.#at(0, 1));
      this.cursorX = 0;
      return;
    }
    if (final === "F") {
      this.cursorY = Math.max(this.top, this.cursorY - this.#at(0, 1));
      this.cursorX = 0;
      return;
    }
    if (final === "G" || final === "`") {
      this.cursorX = Math.max(0, Math.min(this.cols - 1, this.#at(0, 1) - 1));
      this.#wrapNext = false;
      return;
    }
    if (final === "d") {
      this.cursorY = Math.max(0, Math.min(this.rows - 1, this.#at(0, 1) - 1));
      return;
    }
    if (final === "H" || final === "f") {
      this.cursorY = Math.max(0, Math.min(this.rows - 1, this.#at(0, 1) - 1));
      this.cursorX = Math.max(0, Math.min(this.cols - 1, this.#at(1, 1) - 1));
      this.#wrapNext = false;
      return;
    }
    if (final === "J") {
      this.#eraseDisplay(p[0] ?? 0);
      return;
    }
    if (final === "K") {
      this.#eraseLine(p[0] ?? 0);
      return;
    }
    if (final === "L") {
      this.#insertLines(this.#at(0, 1));
      return;
    }
    if (final === "M") {
      this.#deleteLines(this.#at(0, 1));
      return;
    }
    if (final === "P") {
      this.#deleteChars(this.#at(0, 1));
      return;
    }
    if (final === "@") {
      this.#insertChars(this.#at(0, 1));
      return;
    }
    if (final === "X") {
      const n = this.#at(0, 1);
      for (let k = 0; k < n && this.cursorX + k < this.cols; k++) {
        this.#eraseCell(this.cursorY * this.cols + this.cursorX + k);
      }
      return;
    }
    if (final === "S") {
      this.#scrollUp(this.#at(0, 1));
      return;
    }
    if (final === "T") {
      this.#scrollDown(this.#at(0, 1));
      return;
    }
    if (final === "r") {
      const t = Math.max(0, this.#at(0, 1) - 1);
      const b = Math.min(this.rows - 1, (p[1] ?? this.rows) - 1);
      if (t < b) {
        this.top = t;
        this.bottom = b;
        this.cursorX = 0;
        this.cursorY = t;
      }
      return;
    }
    if (final === "s") {
      this.#save();
      return;
    }
    if (final === "u") {
      this.#restore();
      return;
    }
    if (final === "h" || final === "l") {
      this.#mode(final === "h");
      return;
    }
    if (final === "n") {
      // A cursor report. Something that asks and never hears back waits for
      // ever, which is what makes this a reply and not an option.
      if ((p[0] ?? 0) === 6) {
        this.reply += `\x1b[${this.cursorY + 1};${this.cursorX + 1}R`;
      } else if ((p[0] ?? 0) === 5) {
        this.reply += "\x1b[0n";
      }
      return;
    }
    if (final === "c") {
      // "a VT102 with no options", which is what most programs check for.
      this.reply += "\x1b[?6c";
      return;
    }
  }

  #mode(on: boolean): void {
    if (this.#private !== "?") return;
    for (let i = 0; i < this.#params.length; i++) {
      const n = this.#params[i]!;
      if (n === 25) this.cursorVisible = on;
      else if (n === 1000 || n === 1002 || n === 1003 || n === 1006) this.mouse = on;
      else if (n === 2004) this.bracketedPaste = on;
      else if (n === 1049 || n === 47 || n === 1047) this.#alternate(on);
    }
  }

  /// The alternate screen, which is what a full-screen program runs on so that
  /// what was on the terminal before it comes back afterwards.
  #alternate(on: boolean): void {
    if (on === this.#alt) return;
    if (on) {
      this.#altChars = this.chars;
      this.#altFg = this.fg;
      this.#altBg = this.bg;
      this.#altX = this.cursorX;
      this.#altY = this.cursorY;
      this.#blank();
      this.cursorX = 0;
      this.cursorY = 0;
      this.#alt = true;
      return;
    }
    this.chars = this.#altChars;
    this.fg = this.#altFg;
    this.bg = this.#altBg;
    this.cursorX = this.#altX;
    this.cursorY = this.#altY;
    this.#alt = false;
    this.#version++;
  }

  #sgr(): void {
    const p = this.#params;
    if (p.length === 0) {
      this.#fg = 0;
      this.#bg = 0;
      this.#attrs = 0;
      return;
    }
    for (let i = 0; i < p.length; i++) {
      const n = p[i]!;
      if (n === 0) {
        this.#fg = 0;
        this.#bg = 0;
        this.#attrs = 0;
      } else if (n === 1) this.#attrs = or(this.#attrs, A_BOLD);
      else if (n === 2) this.#attrs = or(this.#attrs, A_DIM);
      else if (n === 3) this.#attrs = or(this.#attrs, A_ITALIC);
      else if (n === 4) this.#attrs = or(this.#attrs, A_UNDERLINE);
      else if (n === 5) this.#attrs = or(this.#attrs, A_BLINK);
      else if (n === 7) this.#attrs = or(this.#attrs, A_REVERSE);
      else if (n === 9) this.#attrs = or(this.#attrs, A_STRIKE);
      else if (n === 22) this.#attrs = without(without(this.#attrs, A_BOLD), A_DIM);
      else if (n === 23) this.#attrs = without(this.#attrs, A_ITALIC);
      else if (n === 24) this.#attrs = without(this.#attrs, A_UNDERLINE);
      else if (n === 25) this.#attrs = without(this.#attrs, A_BLINK);
      else if (n === 27) this.#attrs = without(this.#attrs, A_REVERSE);
      else if (n === 29) this.#attrs = without(this.#attrs, A_STRIKE);
      else if (n >= 30 && n <= 37) this.#fg = ANSI[n - 30] ?? 0;
      else if (n === 39) this.#fg = 0;
      else if (n >= 40 && n <= 47) this.#bg = ANSI[n - 40] ?? 0;
      else if (n === 49) this.#bg = 0;
      else if (n >= 90 && n <= 97) this.#fg = ANSI[n - 90 + 8] ?? 0;
      else if (n >= 100 && n <= 107) this.#bg = ANSI[n - 100 + 8] ?? 0;
      else if (n === 38 || n === 48) {
        const kind = p[i + 1] ?? 0;
        let colour = 0;
        if (kind === 5) {
          colour = indexed(p[i + 2] ?? 0);
          i += 2;
        } else if (kind === 2) {
          colour = rgb(p[i + 2] ?? 0, p[i + 3] ?? 0, p[i + 4] ?? 0);
          i += 4;
        } else {
          i += 1;
        }
        if (n === 38) this.#fg = colour;
        else this.#bg = colour;
      }
    }
  }

  #endOsc(): void {
    this.#state = S_GROUND;
    const semi = this.#osc.indexOf(";");
    if (semi < 0) return;
    const kind = this.#osc.slice(0, semi);
    if (kind === "0" || kind === "1" || kind === "2") {
      this.title = this.#osc.slice(semi + 1);
    }
    this.#osc = "";
  }

  // -------------------------------------------------------- the movements

  #save(): void {
    this.#savedX = this.cursorX;
    this.#savedY = this.cursorY;
    this.#savedFg = this.#fg;
    this.#savedBg = this.#bg;
    this.#savedAttrs = this.#attrs;
  }

  #restore(): void {
    this.cursorX = this.#savedX;
    this.cursorY = this.#savedY;
    this.#fg = this.#savedFg;
    this.#bg = this.#savedBg;
    this.#attrs = this.#savedAttrs;
    this.#wrapNext = false;
  }

  #reset(): void {
    this.#fg = 0;
    this.#bg = 0;
    this.#attrs = 0;
    this.top = 0;
    this.bottom = this.rows - 1;
    this.cursorX = 0;
    this.cursorY = 0;
    this.cursorVisible = true;
    this.#blank();
  }

  #lineFeed(): void {
    if (this.cursorY === this.bottom) {
      this.#scrollUp(1);
      return;
    }
    if (this.cursorY < this.rows - 1) this.cursorY++;
  }

  #reverseIndex(): void {
    if (this.cursorY === this.top) {
      this.#scrollDown(1);
      return;
    }
    if (this.cursorY > 0) this.cursorY--;
  }

  /// The scroll region moved up, the top line kept where the whole screen is
  /// the region and thrown away where it is not.
  ///
  /// Keeping it is what scrollback is, and it is only right for the whole
  /// screen: a line scrolled out of a two-row region at the bottom of a
  /// program's display was never history.
  #scrollUp(n: number): void {
    const whole = this.top === 0 && this.bottom === this.rows - 1 && !this.#alt;
    for (let k = 0; k < n; k++) {
      if (whole) this.#remember(this.top);
      for (let y = this.top; y < this.bottom; y++) {
        for (let x = 0; x < this.cols; x++) {
          const to = y * this.cols + x;
          const from = (y + 1) * this.cols + x;
          this.chars[to] = this.chars[from]!;
          this.fg[to] = this.fg[from]!;
          this.bg[to] = this.bg[from]!;
        }
      }
      for (let x = 0; x < this.cols; x++) this.#eraseCell(this.bottom * this.cols + x);
    }
  }

  #scrollDown(n: number): void {
    for (let k = 0; k < n; k++) {
      for (let y = this.bottom; y > this.top; y--) {
        for (let x = 0; x < this.cols; x++) {
          const to = y * this.cols + x;
          const from = (y - 1) * this.cols + x;
          this.chars[to] = this.chars[from]!;
          this.fg[to] = this.fg[from]!;
          this.bg[to] = this.bg[from]!;
        }
      }
      for (let x = 0; x < this.cols; x++) this.#eraseCell(this.top * this.cols + x);
    }
  }

  #remember(y: number): void {
    const chars: string[] = [];
    const fg: number[] = [];
    const bg: number[] = [];
    for (let x = 0; x < this.cols; x++) {
      chars.push(this.chars[y * this.cols + x]!);
      fg.push(this.fg[y * this.cols + x]!);
      bg.push(this.bg[y * this.cols + x]!);
    }
    this.scrollback.push(chars);
    this.scrollbackFg.push(fg);
    this.scrollbackBg.push(bg);
    if (this.scrollback.length > this.scrollbackLimit) {
      this.scrollback.shift();
      this.scrollbackFg.shift();
      this.scrollbackBg.shift();
    }
  }

  #insertLines(n: number): void {
    if (this.cursorY < this.top || this.cursorY > this.bottom) return;
    for (let k = 0; k < n; k++) {
      for (let y = this.bottom; y > this.cursorY; y--) {
        for (let x = 0; x < this.cols; x++) {
          const to = y * this.cols + x;
          const from = (y - 1) * this.cols + x;
          this.chars[to] = this.chars[from]!;
          this.fg[to] = this.fg[from]!;
          this.bg[to] = this.bg[from]!;
        }
      }
      for (let x = 0; x < this.cols; x++) this.#eraseCell(this.cursorY * this.cols + x);
    }
  }

  #deleteLines(n: number): void {
    if (this.cursorY < this.top || this.cursorY > this.bottom) return;
    for (let k = 0; k < n; k++) {
      for (let y = this.cursorY; y < this.bottom; y++) {
        for (let x = 0; x < this.cols; x++) {
          const to = y * this.cols + x;
          const from = (y + 1) * this.cols + x;
          this.chars[to] = this.chars[from]!;
          this.fg[to] = this.fg[from]!;
          this.bg[to] = this.bg[from]!;
        }
      }
      for (let x = 0; x < this.cols; x++) this.#eraseCell(this.bottom * this.cols + x);
    }
  }

  #insertChars(n: number): void {
    const row = this.cursorY * this.cols;
    for (let k = 0; k < n; k++) {
      for (let x = this.cols - 1; x > this.cursorX; x--) {
        this.chars[row + x] = this.chars[row + x - 1]!;
        this.fg[row + x] = this.fg[row + x - 1]!;
        this.bg[row + x] = this.bg[row + x - 1]!;
      }
      this.#eraseCell(row + this.cursorX);
    }
  }

  #deleteChars(n: number): void {
    const row = this.cursorY * this.cols;
    for (let k = 0; k < n; k++) {
      for (let x = this.cursorX; x < this.cols - 1; x++) {
        this.chars[row + x] = this.chars[row + x + 1]!;
        this.fg[row + x] = this.fg[row + x + 1]!;
        this.bg[row + x] = this.bg[row + x + 1]!;
      }
      this.#eraseCell(row + this.cols - 1);
    }
  }

  #eraseDisplay(how: number): void {
    const cur = this.cursorY * this.cols + this.cursorX;
    const n = this.cols * this.rows;
    if (how === 0) for (let i = cur; i < n; i++) this.#eraseCell(i);
    else if (how === 1) for (let i = 0; i <= cur && i < n; i++) this.#eraseCell(i);
    else for (let i = 0; i < n; i++) this.#eraseCell(i);
  }

  #eraseLine(how: number): void {
    const row = this.cursorY * this.cols;
    if (how === 0) for (let x = this.cursorX; x < this.cols; x++) this.#eraseCell(row + x);
    else if (how === 1) for (let x = 0; x <= this.cursorX && x < this.cols; x++) this.#eraseCell(row + x);
    else for (let x = 0; x < this.cols; x++) this.#eraseCell(row + x);
  }

  /// The reply the child is waiting for, taken.
  takeReply(): string {
    const out = this.reply;
    this.reply = "";
    return out;
  }

  // ------------------------------------------------------------- drawing

  /// The grid, drawn into an area.
  ///
  /// `back` is how many scrollback lines to show above the live screen, which
  /// is what a wheel over the pane changes. Runs of one style go in one call:
  /// a screen of `ls` output is a few hundred runs rather than two thousand
  /// cells, and that is the difference between a pane that costs a frame and
  /// one that costs six.
  render(s: Surface, back: number): void {
    const area = s.area;
    if (area.empty) return;
    const shown = Math.max(0, Math.min(this.scrollback.length, back));
    for (let y = 0; y < area.h; y++) {
      const fromHistory = y < shown;
      const at = fromHistory ? this.scrollback.length - shown + y : y - shown;
      if (!fromHistory && at >= this.rows) break;
      const chars = fromHistory ? this.scrollback[at]! : this.chars;
      const fgs = fromHistory ? this.scrollbackFg[at]! : this.fg;
      const bgs = fromHistory ? this.scrollbackBg[at]! : this.bg;
      const base = fromHistory ? 0 : at * this.cols;
      let x = 0;
      while (x < this.cols && x < area.w) {
        const fg = fgs[base + x]!;
        const bg = bgs[base + x]!;
        let end = x;
        let text = "";
        while (end < this.cols && end < area.w && fgs[base + end] === fg && bgs[base + end] === bg) {
          text += chars[base + end]!;
          end++;
        }
        if (text !== "") s.textIn(x, y, area.w - x, text, Style.of(fg, bg));
        x = end;
      }
    }
  }

  /// Where the terminal's own cursor belongs inside an area, or -1 across.
  cursorAt(area: Rect, back: number): number[] {
    if (!this.cursorVisible) return [-1, -1];
    const y = this.cursorY + Math.max(0, Math.min(this.scrollback.length, back));
    if (y >= area.h) return [-1, -1];
    return [area.x + this.cursorX, area.y + y];
  }
}

/// Setting one bit of an attribute word, and clearing one.
///
/// Not `|` and not `&~`. TypeScript's bitwise operators work on 32-bit
/// integers, and two of these sit above that: `x | A_STRIKE` is `x` and
/// `x | A_DIM` is negative. Doubles hold every one of them exactly.
function or(word: number, bit: number): number {
  return Math.floor(word / bit) % 2 === 1 ? word : word + bit;
}

function without(word: number, bit: number): number {
  return Math.floor(word / bit) % 2 === 1 ? word - bit : word;
}

/// Whether a codepoint joins the cell before it rather than taking one of its
/// own. The combining ranges plus the zero-width joiner, which is what holds a
/// family emoji together.
function combining(code: number): boolean {
  if (code === 0x200d || code === 0xfe0f || code === 0xfe0e) return true;
  if (code >= 0x0300 && code <= 0x036f) return true;
  if (code >= 0x1ab0 && code <= 0x1aff) return true;
  if (code >= 0x20d0 && code <= 0x20ff) return true;
  if (code >= 0xfe20 && code <= 0xfe2f) return true;
  if (code >= 0x1f3fb && code <= 0x1f3ff) return true;
  return false;
}

/// What a key becomes on the way to a child.
///
/// The other half of a terminal pane, and the half that is easy to get wrong
/// quietly: a shell that never sees `\r` for enter looks like it has hung, and
/// one sent `\n` instead runs the line twice under some line disciplines.
export function keyBytes(e: Event, application: boolean): string {
  if (!e.isKey) return "";
  const k = e.name;
  const up = application ? "\x1bOA" : "\x1b[A";
  const down = application ? "\x1bOB" : "\x1b[B";
  const right = application ? "\x1bOC" : "\x1b[C";
  const left = application ? "\x1bOD" : "\x1b[D";
  if (k === "up") return e.ctrl ? "\x1b[1;5A" : up;
  if (k === "down") return e.ctrl ? "\x1b[1;5B" : down;
  if (k === "right") return e.ctrl ? "\x1b[1;5C" : right;
  if (k === "left") return e.ctrl ? "\x1b[1;5D" : left;
  if (k === "home") return "\x1b[H";
  if (k === "end") return "\x1b[F";
  if (k === "pageup") return "\x1b[5~";
  if (k === "pagedown") return "\x1b[6~";
  if (k === "insert") return "\x1b[2~";
  if (k === "delete") return "\x1b[3~";
  // Carriage return and not a line feed: that is what a terminal in raw mode
  // sends and what the line discipline turns into a newline on the far side.
  if (k === "enter") return "\r";
  if (k === "tab") return "\t";
  if (k === "backspace") return "\x7f";
  if (k === "escape") return "\x1b";
  if (k === "space") return e.ctrl ? "\x00" : " ";
  if (e.ch === "") return "";
  if (e.ctrl) {
    const c = e.ch.charCodeAt(0);
    // ctrl-A is 1 and ctrl-@ is 0, which is the whole of what the control key
    // does to a letter.
    if (c >= 97 && c <= 122) return String.fromCharCode(c - 96);
    if (c >= 64 && c <= 95) return String.fromCharCode(c - 64);
    return e.ch;
  }
  if (e.alt) return "\x1b" + e.ch;
  return e.ch;
}
