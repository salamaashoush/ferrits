// What a widget draws through, and the loop it draws in.

import {
  clear,
  fillRect,
  height,
  hideCursor,
  init,
  peekEvent,
  pollEvent,
  present,
  print,
  restyle,
  setCell,
  setCellCode,
  setCursor,
  setCursorStyle,
  setInputMode,
  shutdown,
  width,
  widthOf,
  MOD_ALT,
  MOD_CTRL,
  MOD_MOTION,
  MOD_SHIFT,
  STYLE_DIM,
  STYLE_REVERSE,
} from "ferrits:tui";

import { Rect } from "./geometry.ts";
import { Align, Style } from "./style.ts";

/// A region of the screen, and the only thing a widget is allowed to write to.
///
/// **Not a second cell buffer.** termbox already holds one and diffs it against
/// what the terminal is showing, and a buffer here would be a copy of that
/// copied into it once a frame: the same bytes moved twice for nothing. What
/// this adds is the clipping, so a widget handed a 20-column area cannot write
/// the 21st column of the widget beside it, which is the invariant a cell
/// buffer was providing rather than the storage.
export class Surface {
  readonly area: Rect;

  constructor(area: Rect) {
    this.area = area;
  }

  /// The same screen seen through a smaller window. Coordinates are the new
  /// area's, and nothing outside it can be reached.
  sub(area: Rect): Surface {
    return new Surface(area.intersect(this.area));
  }

  /// One cell, holding one grapheme cluster however many codepoints that took.
  cell(x: number, y: number, ch: string, style: Style): void {
    if (x < 0 || y < 0 || x >= this.area.w || y >= this.area.h) return;
    setCell(this.area.x + x, this.area.y + y, ch, style.fg, style.bg);
  }

  /// A run of text, cut to what is left of the line. Answers the columns it
  /// took, which is what a caller placing the next run needs.
  ///
  /// A run starting left of the area is not drawn at all rather than drawn from
  /// its middle: cutting columns off the front of a string means walking its
  /// clusters, and a caller scrolling horizontally has the string and can do it
  /// once instead of on every draw.
  text(x: number, y: number, s: string, style: Style): number {
    return this.textIn(x, y, this.area.w - x, s, style);
  }

  /// The same, in a column budget narrower than the rest of the line: a table
  /// cell, or a label that must not run into the one beside it.
  ///
  /// One call and no allocation, which is what a table wanted: a sub-surface
  /// per cell was a `Rect` and a `Surface` for every cell of every frame, and
  /// the answer already says how many columns went in so nothing has to measure
  /// the string a second time.
  textIn(x: number, y: number, w: number, s: string, style: Style): number {
    if (x < 0 || y < 0 || x >= this.area.w || y >= this.area.h) return 0;
    const room = Math.min(w, this.area.w - x);
    if (room <= 0) return 0;
    return print(this.area.x + x, this.area.y + y, style.fg, style.bg, s, room);
  }

  /// The same, placed in a width rather than at a column.
  aligned(y: number, s: string, style: Style, align: number, w: number): number {
    const used = widthOf(s);
    let x = 0;
    if (align === Align.centre) x = Math.floor((w - used) / 2);
    else if (align === Align.right) x = w - used;
    if (x < 0) x = 0;
    return this.text(x, y, s, style);
  }

  /// A rectangle of one character, which is what a background, a highlighted
  /// row and a bar all are. One call rather than one per cell: an 80x24
  /// background was 1920 crossings of the boundary and 1920 decodes of the
  /// same string.
  rect(x: number, y: number, w: number, h: number, ch: string, style: Style): void {
    const x0 = Math.max(0, x);
    const y0 = Math.max(0, y);
    const x1 = Math.min(this.area.w, x + w);
    const y1 = Math.min(this.area.h, y + h);
    if (x1 <= x0 || y1 <= y0) return;
    fillRect(
      this.area.x + x0,
      this.area.y + y0,
      x1 - x0,
      y1 - y0,
      ch,
      style.fg,
      style.bg,
    );
  }

  /// Every cell of the area, which is what a widget with a background does
  /// before it draws anything on top.
  fill(ch: string, style: Style): void {
    this.rect(0, 0, this.area.w, this.area.h, ch, style);
  }

  hline(x: number, y: number, w: number, ch: string, style: Style): void {
    this.rect(x, y, w, 1, ch, style);
  }

  vline(x: number, y: number, h: number, ch: string, style: Style): void {
    this.rect(x, y, 1, h, ch, style);
  }

  /// Everything already drawn in this area, dimmed.
  ///
  /// What a modal does to the screen behind it. The characters are untouched,
  /// which is the whole point: nothing here can read them back and redraw them,
  /// and a fill would erase what the dimming is meant to leave visible.
  dim(): void {
    restyle(this.area.x, this.area.y, this.area.w, this.area.h, STYLE_DIM);
  }

  /// The same, replacing the background instead: a wash of colour over
  /// whatever is beneath, keeping the text.
  tint(bg: number): void {
    restyle(this.area.x, this.area.y, this.area.w, this.area.h, 0, bg);
  }

  /// The two colours of everything here, swapped, which is what a block cursor
  /// over a character it must not lose is: the same cell, read back the other
  /// way round. Drawing a cursor as a cell of its own would have to know which
  /// character it was covering, and nothing above termbox can read one back.
  reverse(): void {
    restyle(this.area.x, this.area.y, this.area.w, this.area.h, STYLE_REVERSE);
  }

  /// One cell from a codepoint rather than a string, for a caller that
  /// computed the character: a braille canvas would otherwise allocate a
  /// string per plotted cell per frame and have it decoded straight back.
  code(x: number, y: number, code: number, style: Style): void {
    if (x < 0 || y < 0 || x >= this.area.w || y >= this.area.h) return;
    setCellCode(this.area.x + x, this.area.y + y, code, style.fg, style.bg);
  }
}

/// What `pollEvent` answered, with the modifier word read out.
export class Event {
  readonly type: string;
  readonly name: string;
  readonly ch: string;
  readonly button: string;
  readonly x: number;
  readonly y: number;
  readonly ctrl: boolean;
  readonly alt: boolean;
  readonly shift: boolean;
  readonly motion: boolean;

  constructor(
    type: string,
    name: string,
    ch: string,
    button: string,
    x: number,
    y: number,
    mods: number,
  ) {
    this.type = type;
    this.name = name;
    this.ch = ch;
    this.button = button;
    this.x = x;
    this.y = y;
    this.ctrl = Math.floor(mods / MOD_CTRL) % 2 === 1;
    this.alt = Math.floor(mods / MOD_ALT) % 2 === 1;
    this.shift = Math.floor(mods / MOD_SHIFT) % 2 === 1;
    this.motion = Math.floor(mods / MOD_MOTION) % 2 === 1;
  }

  get isKey(): boolean {
    return this.type === "key";
  }
  get isResize(): boolean {
    return this.type === "resize";
  }
  get isMouse(): boolean {
    return this.type === "mouse";
  }

  /// A button going down, which is what a click is: `motion` is the drag that
  /// follows one and `"release"` is the end of it.
  get isPress(): boolean {
    return this.isMouse && !this.motion && this.button !== "release" && !this.isWheel;
  }
  /// The pointer moving with a button held. Motion with no button is
  /// `isHover`, which the terminal reports as a release that moved.
  get isDrag(): boolean {
    return this.isMouse && this.motion && this.button !== "release";
  }
  get isRelease(): boolean {
    return this.isMouse && this.button === "release";
  }
  get isWheel(): boolean {
    return this.button === "wheelUp" || this.button === "wheelDown";
  }
  /// The pointer moving with no button held, which is what hovering is.
  ///
  /// It arrives as a release that moved, because that is how the terminal
  /// reports it: button three with the motion bit. Only sent at all where the
  /// program asked for `setInputMode(mode, "hover")`.
  get isHover(): boolean {
    return this.isMouse && this.motion && this.button === "release";
  }
  /// -1 for a wheel up and 1 for a wheel down, and 0 for anything else, which
  /// is what a list adds to its selection.
  get wheel(): number {
    if (this.button === "wheelUp") return -1;
    if (this.button === "wheelDown") return 1;
    return 0;
  }

  /// `"ctrl-c"`, `"alt-x"`, `"up"`, which is what a key binding is written
  /// against: one string compare rather than four fields tested in order.
  get binding(): string {
    let s = "";
    if (this.ctrl) s += "ctrl-";
    if (this.alt) s += "alt-";
    if (this.shift && this.name.length > 1) s += "shift-";
    return s + this.name;
  }
}

function eventOf(e: {
  type: string;
  name: string;
  ch: string;
  mods: number;
  button: string;
  x: number;
  y: number;
}): Event {
  return new Event(e.type, e.name, e.ch, e.button, e.x, e.y, e.mods);
}

/// The terminal, for the whole of a program's run.
///
/// `draw` is the frame: clear, hand the whole screen to the callback, present.
/// That is termbox's own model and it is why nothing here keeps a cell buffer.
export class Terminal {
  #open: boolean;

  constructor() {
    this.#open = false;
  }

  /// Raw mode, the alternate screen and truecolor. `mouse` asks for the
  /// button and motion reports as well, which not every terminal sends.
  /// `"off"`, `"click"` or `"hover"`. The last asks the terminal for motion
  /// with no button held, which it does not send otherwise and which nothing
  /// but `close` turns back off.
  open(mouse: "off" | "click" | "hover"): Terminal {
    init();
    setInputMode("esc", mouse);
    hideCursor();
    this.#open = true;
    return this;
  }

  close(): void {
    if (!this.#open) return;
    this.#open = false;
    shutdown();
  }

  get area(): Rect {
    return new Rect(0, 0, width(), height());
  }

  /// One frame. The callback is handed the whole screen and everything it draws
  /// is diffed against what is already there, so a one-row change costs one SGR,
  /// one cursor move and the text.
  draw(render: (s: Surface) => void): void {
    clear();
    render(new Surface(this.area));
    present();
  }

  /// Where the cursor is left after a frame, for a widget that owns one.
  cursor(x: number, y: number): void {
    setCursor(x, y);
  }
  noCursor(): void {
    hideCursor();
  }

  /// What the cursor looks like: `"block"`, `"bar"`, `"underline"`, each with
  /// a `-blink` form, and `"default"` for whatever the terminal had.
  ///
  /// Sent to the terminal rather than drawn, so it is the real cursor that
  /// changes shape. Not every terminal obeys it and none reports whether it
  /// did, which is why a program that cares also shows the mode somewhere a
  /// person can read.
  cursorStyle(style: "block" | "block-blink" | "underline" | "underline-blink" | "bar" | "bar-blink" | "default"): void {
    setCursorStyle(style);
  }

  /// Blocks until something arrives.
  wait(): Event {
    return eventOf(pollEvent());
  }

  /// The same with a deadline. `undefined` where the time ran out, which is an
  /// answer and not a failure: a program with its own work to do between frames
  /// asks this and carries on.
  waitFor(ms: number): Event | undefined {
    const e = peekEvent(ms);
    return e === undefined ? undefined : eventOf(e);
  }
}
