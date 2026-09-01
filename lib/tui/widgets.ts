// The widget layer of `tsllvm:tui`, compiled with the program that draws it.
//
// This is TypeScript rather than C on purpose, and the reason is the same one
// the compiler's own `CLAUDE.md` gives: where whole-program compilation reaches
// the same answer by a shorter route, take the shorter route. A widget tree is
// monomorphic classes with vtables over reference counting, with no collector
// to pause a frame, and every call from a program into a widget is a call the
// optimiser can see through. The alternative was a line of `src/api/tui.rs` per
// widget method, and a boundary in the middle of the render pass.

export { Rect, Constraint, Layout, centred } from "./geometry.ts";
export { Align, Color, Line, Span, Style, rgb } from "./style.ts";
export { Event, Surface, Terminal } from "./surface.ts";
export {
  Clock, Pulse, Tween, Tweens, easeIn, easeInOut, easeOut, lerp, mix,
} from "./anim.ts";

import { widthOf } from "tsllvm:tui";
import { Constraint, Layout, Rect } from "./geometry.ts";
import { Align, Color, Line, Style } from "./style.ts";
import { Surface } from "./surface.ts";

/// Everything that can be drawn into an area.
///
/// One method, so the vtable is one slot and a `Widget[]` is a list of things
/// the render pass calls through without asking what they are.
export abstract class Widget {
  abstract render(s: Surface): void;
}

// ------------------------------------------------------------------- text

/// The lines a string breaks into inside a width, at word boundaries where it
/// can and mid-word where a single word is longer than the line.
///
/// Measured in columns rather than characters, from the same walk that draws:
/// a paragraph of CJK wraps at half the character count and one of combining
/// marks at more than it.
export function wrap(text: string, width: number): string[] {
  const out: string[] = [];
  if (width <= 0) return out;
  const paragraphs = text.split("\n");
  for (let p = 0; p < paragraphs.length; p++) {
    const words = paragraphs[p]!.split(" ");
    let line = "";
    let used = 0;
    for (let i = 0; i < words.length; i++) {
      const word = words[i]!;
      const w = widthOf(word);
      if (used === 0) {
        // A word that cannot fit on a line of its own is broken rather than
        // dropped, one column short of the edge at a time.
        if (w <= width) {
          line = word;
          used = w;
        } else {
          let rest = word;
          while (widthOf(rest) > width) {
            let cut = rest.length;
            while (cut > 1 && widthOf(rest.slice(0, cut)) > width) cut--;
            out.push(rest.slice(0, cut));
            rest = rest.slice(cut);
          }
          line = rest;
          used = widthOf(rest);
        }
      } else if (used + 1 + w <= width) {
        line += " " + word;
        used += 1 + w;
      } else {
        out.push(line);
        line = "";
        used = 0;
        i--;
      }
    }
    out.push(line);
  }
  return out;
}

// ------------------------------------------------------------------ block

/// Which sides a block draws.
export const Borders = {
  none: 0,
  top: 1,
  right: 2,
  bottom: 4,
  left: 8,
  all: 15,
};

/// The six characters a box is drawn from.
export class BorderSet {
  readonly topLeft: string;
  readonly topRight: string;
  readonly bottomLeft: string;
  readonly bottomRight: string;
  readonly horizontal: string;
  readonly vertical: string;

  constructor(
    topLeft: string,
    topRight: string,
    bottomLeft: string,
    bottomRight: string,
    horizontal: string,
    vertical: string,
  ) {
    this.topLeft = topLeft;
    this.topRight = topRight;
    this.bottomLeft = bottomLeft;
    this.bottomRight = bottomRight;
    this.horizontal = horizontal;
    this.vertical = vertical;
  }

  static plain(): BorderSet {
    return new BorderSet("┌", "┐", "└", "┘", "─", "│");
  }
  static rounded(): BorderSet {
    return new BorderSet("╭", "╮", "╰", "╯", "─", "│");
  }
  static double(): BorderSet {
    return new BorderSet("╔", "╗", "╚", "╝", "═", "║");
  }
  static thick(): BorderSet {
    return new BorderSet("┏", "┓", "┗", "┛", "━", "┃");
  }
}

/// A border, a title and a background, around whatever goes inside it.
///
/// `inner` is what the thing inside gets, and is the whole of how a block
/// composes: a widget is handed the area a block left it and never knows there
/// was a border.
export class Block extends Widget {
  borders: number;
  set: BorderSet;
  style: Style;
  borderStyle: Style;
  title: Line | undefined;
  titleAlign: number;

  constructor() {
    super();
    this.borders = Borders.none;
    this.set = BorderSet.plain();
    this.style = Style.none();
    this.borderStyle = Style.none();
    this.title = undefined;
    this.titleAlign = Align.left;
  }

  static bordered(): Block {
    const b = new Block();
    b.borders = Borders.all;
    return b;
  }

  withTitle(title: string): Block {
    this.title = Line.raw(title);
    return this;
  }
  withTitleLine(title: Line): Block {
    this.title = title;
    return this;
  }
  withTitleAlign(align: number): Block {
    this.titleAlign = align;
    return this;
  }
  withBorders(borders: number): Block {
    this.borders = borders;
    return this;
  }
  withSet(set: BorderSet): Block {
    this.set = set;
    return this;
  }
  withStyle(style: Style): Block {
    this.style = style;
    return this;
  }
  withBorderStyle(style: Style): Block {
    this.borderStyle = style;
    return this;
  }

  #has(side: number): boolean {
    return Math.floor(this.borders / side) % 2 === 1;
  }

  /// The area left for whatever the block contains.
  inner(area: Rect): Rect {
    let x = area.x;
    let y = area.y;
    let w = area.w;
    let h = area.h;
    if (this.#has(Borders.left)) {
      x += 1;
      w -= 1;
    }
    if (this.#has(Borders.right)) w -= 1;
    if (this.#has(Borders.top)) {
      y += 1;
      h -= 1;
    } else if (this.title !== undefined) {
      // A title with no top border still takes the row it is written on.
      y += 1;
      h -= 1;
    }
    if (this.#has(Borders.bottom)) h -= 1;
    return new Rect(x, y, w < 0 ? 0 : w, h < 0 ? 0 : h);
  }

  render(s: Surface): void {
    const w = s.area.w;
    const h = s.area.h;
    if (w === 0 || h === 0) return;
    if (this.style.bg !== 0 || this.style.fg !== 0) s.fill(" ", this.style);

    const set = this.set;
    const bs = this.borderStyle;
    if (this.#has(Borders.top)) s.hline(0, 0, w, set.horizontal, bs);
    if (this.#has(Borders.bottom)) s.hline(0, h - 1, w, set.horizontal, bs);
    if (this.#has(Borders.left)) s.vline(0, 0, h, set.vertical, bs);
    if (this.#has(Borders.right)) s.vline(w - 1, 0, h, set.vertical, bs);
    if (this.#has(Borders.top) && this.#has(Borders.left)) s.cell(0, 0, set.topLeft, bs);
    if (this.#has(Borders.top) && this.#has(Borders.right)) {
      s.cell(w - 1, 0, set.topRight, bs);
    }
    if (this.#has(Borders.bottom) && this.#has(Borders.left)) {
      s.cell(0, h - 1, set.bottomLeft, bs);
    }
    if (this.#has(Borders.bottom) && this.#has(Borders.right)) {
      s.cell(w - 1, h - 1, set.bottomRight, bs);
    }

    const title = this.title;
    if (title === undefined) return;
    // Inside the corners, so a title never overwrites one.
    const room = w - 2;
    if (room <= 0) return;
    const text = title.text;
    const used = Math.min(widthOf(text), room);
    let at = 1;
    if (this.titleAlign === Align.centre) at = 1 + Math.floor((room - used) / 2);
    else if (this.titleAlign === Align.right) at = 1 + (room - used);
    let x = at;
    for (let i = 0; i < title.spans.length; i++) {
      const span = title.spans[i]!;
      x += s.text(x, 0, span.text, span.style);
    }
  }
}

// -------------------------------------------------------------- paragraph

/// Lines of styled text in an area, wrapped or not, with a scroll offset.
export class Paragraph extends Widget {
  lines: Line[];
  block: Block | undefined;
  style: Style;
  align: number;
  wrapped: boolean;
  scroll: number;

  constructor(lines: Line[]) {
    super();
    this.lines = lines;
    this.block = undefined;
    this.style = Style.none();
    this.align = Align.left;
    this.wrapped = false;
    this.scroll = 0;
  }

  static of(text: string): Paragraph {
    const raw = text.split("\n");
    const lines: Line[] = [];
    for (let i = 0; i < raw.length; i++) lines.push(Line.raw(raw[i]!));
    return new Paragraph(lines);
  }

  withBlock(block: Block): Paragraph {
    this.block = block;
    return this;
  }
  withStyle(style: Style): Paragraph {
    this.style = style;
    return this;
  }
  withAlign(align: number): Paragraph {
    this.align = align;
    return this;
  }
  withWrap(on: boolean): Paragraph {
    this.wrapped = on;
    return this;
  }
  withScroll(lines: number): Paragraph {
    this.scroll = lines < 0 ? 0 : lines;
    return this;
  }

  /// How many lines this needs at a width, which is what a caller sizing a
  /// dialog around it asks.
  height(width: number): number {
    if (!this.wrapped) return this.lines.length;
    let n = 0;
    for (let i = 0; i < this.lines.length; i++) {
      n += wrap(this.lines[i]!.text, width).length;
    }
    return n;
  }

  render(s: Surface): void {
    let target = s;
    const block = this.block;
    if (block !== undefined) {
      block.render(s);
      target = s.sub(block.inner(s.area));
    }
    if (target.area.empty) return;

    // Wrapping loses the spans, so a wrapped paragraph is drawn as text in the
    // line's first style rather than as runs. That is the honest trade: keeping
    // them would mean cutting a span at a column, which is the cluster walk
    // again and a second place it can disagree with the one that draws.
    const w = target.area.w;
    const rows: Line[] = [];
    for (let i = 0; i < this.lines.length; i++) {
      const line = this.lines[i]!;
      if (!this.wrapped) {
        rows.push(line);
        continue;
      }
      const style = line.spans.length > 0 ? line.spans[0]!.style : this.style;
      const parts = wrap(line.text, w);
      for (let k = 0; k < parts.length; k++) rows.push(Line.styled(parts[k]!, style));
    }

    for (let y = 0; y < target.area.h; y++) {
      const at = y + this.scroll;
      if (at >= rows.length) break;
      const line = rows[at]!;
      if (this.align === Align.left) {
        let x = 0;
        for (let i = 0; i < line.spans.length; i++) {
          const span = line.spans[i]!;
          x += target.text(x, y, span.text, span.style);
        }
      } else {
        const style = line.spans.length > 0 ? line.spans[0]!.style : this.style;
        target.aligned(y, line.text, style, this.align, w);
      }
    }
  }
}

// ------------------------------------------------------------------- list

/// Which item a list is on, kept by the caller so that the widget stays a
/// description of a frame rather than something with a lifetime.
export class ListState {
  selected: number;
  offset: number;

  constructor() {
    this.selected = -1;
    this.offset = 0;
  }

  select(i: number): void {
    this.selected = i;
  }

  /// Move the selection, keeping it inside the list and wrapping at the ends,
  /// which is what every list in a terminal does.
  move(by: number, count: number): void {
    if (count === 0) {
      this.selected = -1;
      return;
    }
    let next = this.selected < 0 ? 0 : this.selected + by;
    while (next < 0) next += count;
    this.selected = next % count;
  }

  /// The first visible item, given how many rows there are to show. Scrolls by
  /// the least that keeps the selection on screen.
  scrollTo(height: number, count: number): number {
    if (height <= 0) return 0;
    if (this.selected < 0) return Math.min(this.offset, Math.max(0, count - height));
    if (this.selected < this.offset) this.offset = this.selected;
    else if (this.selected >= this.offset + height) {
      this.offset = this.selected - height + 1;
    }
    if (this.offset > count - height) this.offset = Math.max(0, count - height);
    if (this.offset < 0) this.offset = 0;
    return this.offset;
  }
}

export class List extends Widget {
  items: Line[];
  block: Block | undefined;
  style: Style;
  highlight: Style;
  symbol: string;
  state: ListState;

  constructor(items: Line[], state: ListState) {
    super();
    this.items = items;
    this.state = state;
    this.block = undefined;
    this.style = Style.none();
    this.highlight = Style.none().reverse();
    this.symbol = "";
  }

  static of(items: string[], state: ListState): List {
    const lines: Line[] = [];
    for (let i = 0; i < items.length; i++) lines.push(Line.raw(items[i]!));
    return new List(lines, state);
  }

  withBlock(block: Block): List {
    this.block = block;
    return this;
  }
  withStyle(style: Style): List {
    this.style = style;
    return this;
  }
  withHighlight(style: Style): List {
    this.highlight = style;
    return this;
  }
  withSymbol(symbol: string): List {
    this.symbol = symbol;
    return this;
  }

  /// The area this draws its items into, which is what a hit test measures
  /// against and what `render` draws into.
  inner(area: Rect): Rect {
    return this.block === undefined ? area : this.block.inner(area);
  }

  /// Which item is under a screen position, or -1.
  ///
  /// Answered by repeating the arithmetic `render` did rather than from a table
  /// of rectangles kept since the last frame: a widget here describes a frame
  /// and does not remember one, so there is nothing to go stale. It reads the
  /// scroll the last frame settled on, which is what the position was over.
  rowAt(area: Rect, x: number, y: number): number {
    const inner = this.inner(area);
    if (!inner.contains(x, y)) return -1;
    const i = y - inner.y + this.state.offset;
    return i < this.items.length ? i : -1;
  }

  render(s: Surface): void {
    let target = s;
    const block = this.block;
    if (block !== undefined) {
      block.render(s);
      target = s.sub(block.inner(s.area));
    }
    if (target.area.empty) return;

    const h = target.area.h;
    const offset = this.state.scrollTo(h, this.items.length);
    const symbolWidth = widthOf(this.symbol);
    const blank = " ".repeat(symbolWidth);

    for (let row = 0; row < h; row++) {
      const i = row + offset;
      if (i >= this.items.length) break;
      const chosen = i === this.state.selected;
      const style = chosen ? this.highlight : this.style;
      // The whole row takes the highlight, not just the text: a selection that
      // stops where the text does reads as a word rather than as a row.
      if (chosen) target.hline(0, row, target.area.w, " ", style);
      let x = 0;
      if (symbolWidth > 0) x += target.text(0, row, chosen ? this.symbol : blank, style);
      const line = this.items[i]!;
      for (let k = 0; k < line.spans.length; k++) {
        const span = line.spans[k]!;
        x += target.text(x, row, span.text, chosen ? style : span.style);
      }
    }
  }
}

// ------------------------------------------------------------------ table

export class Row {
  readonly cells: Line[];
  readonly style: Style;

  constructor(cells: Line[], style: Style) {
    this.cells = cells;
    this.style = style;
  }

  static of(cells: string[]): Row {
    const lines: Line[] = [];
    for (let i = 0; i < cells.length; i++) lines.push(Line.raw(cells[i]!));
    return new Row(lines, Style.none());
  }

  static styled(cells: string[], style: Style): Row {
    const lines: Line[] = [];
    for (let i = 0; i < cells.length; i++) lines.push(Line.raw(cells[i]!));
    return new Row(lines, style);
  }
}

/// Columns divided by the same solver the screen is, so a table's columns and
/// the panes around it are described the same way.
export class Table extends Widget {
  rows: Row[];
  widths: Constraint[];
  header: Row | undefined;
  block: Block | undefined;
  style: Style;
  highlight: Style;
  state: ListState;
  spacing: number;

  constructor(rows: Row[], widths: Constraint[], state: ListState) {
    super();
    this.rows = rows;
    this.widths = widths;
    this.state = state;
    this.header = undefined;
    this.block = undefined;
    this.style = Style.none();
    this.highlight = Style.none().reverse();
    this.spacing = 1;
  }

  withHeader(header: Row): Table {
    this.header = header;
    return this;
  }
  withBlock(block: Block): Table {
    this.block = block;
    return this;
  }
  withStyle(style: Style): Table {
    this.style = style;
    return this;
  }
  withHighlight(style: Style): Table {
    this.highlight = style;
    return this;
  }
  withSpacing(cells: number): Table {
    this.spacing = cells;
    return this;
  }

  /// The area this draws into, which is what a hit test measures against.
  inner(area: Rect): Rect {
    return this.block === undefined ? area : this.block.inner(area);
  }

  /// The columns, at the widths the last frame gave them, relative to `inner`.
  columns(area: Rect): Rect[] {
    const inner = this.inner(area);
    return Layout.horizontal(this.widths)
      .spacing(this.spacing)
      .split(new Rect(0, 0, inner.w, 1));
  }

  /// Which row is under a screen position, or -1. The header is not a row.
  rowAt(area: Rect, x: number, y: number): number {
    const inner = this.inner(area);
    if (!inner.contains(x, y)) return -1;
    const top = this.header === undefined ? 0 : 1;
    const r = y - inner.y - top;
    if (r < 0) return -1;
    const i = r + this.state.offset;
    return i < this.rows.length ? i : -1;
  }

  /// Which column is under a screen position, or -1. What a click on the
  /// header means, which is how a table is sorted by the column clicked.
  columnAt(area: Rect, x: number, y: number): number {
    const inner = this.inner(area);
    if (!inner.contains(x, y)) return -1;
    const at = x - inner.x;
    const columns = this.columns(area);
    for (let c = 0; c < columns.length; c++) {
      const col = columns[c]!;
      if (at >= col.x && at < col.right) return c;
    }
    return -1;
  }

  /// Whether a position is on the header row at all.
  onHeader(area: Rect, x: number, y: number): boolean {
    if (this.header === undefined) return false;
    const inner = this.inner(area);
    return inner.contains(x, y) && y === inner.y;
  }

  #drawRow(target: Surface, y: number, row: Row, columns: Rect[], style: Style): void {
    for (let c = 0; c < columns.length && c < row.cells.length; c++) {
      const col = columns[c]!;
      if (col.w === 0) continue;
      const cell = row.cells[c]!;
      let x = col.x;
      for (let k = 0; k < cell.spans.length; k++) {
        if (x >= col.right) break;
        const span = cell.spans[k]!;
        // The budget is the column's, and what comes back is what went in, so
        // nothing here measures the string or allocates a view of the cell.
        x += target.textIn(x, y, col.right - x, span.text, style);
      }
    }
  }

  render(s: Surface): void {
    let target = s;
    const block = this.block;
    if (block !== undefined) {
      block.render(s);
      target = s.sub(block.inner(s.area));
    }
    if (target.area.empty) return;

    const columns = Layout.horizontal(this.widths)
      .spacing(this.spacing)
      .split(new Rect(0, 0, target.area.w, 1));

    let top = 0;
    const header = this.header;
    if (header !== undefined) {
      this.#drawRow(target, 0, header, columns, header.style);
      top = 1;
    }

    const h = target.area.h - top;
    if (h <= 0) return;
    const offset = this.state.scrollTo(h, this.rows.length);
    for (let r = 0; r < h; r++) {
      const i = r + offset;
      if (i >= this.rows.length) break;
      const row = this.rows[i]!;
      const chosen = i === this.state.selected;
      const style = chosen ? this.highlight : row.style;
      if (chosen) target.hline(0, top + r, target.area.w, " ", style);
      this.#drawRow(target, top + r, row, columns, style);
    }
  }
}

// ------------------------------------------------------------------ gauge

/// A bar filled to a ratio, with the label centred over it.
///
/// The last cell is drawn as one of the eighth-blocks, so the bar moves at
/// eight times the resolution the column count would give: at 30 columns that
/// is 240 steps rather than 30, which is the difference between a progress bar
/// that moves and one that jumps.
export class Gauge extends Widget {
  ratio: number;
  label: string | undefined;
  block: Block | undefined;
  style: Style;
  fillStyle: Style;

  constructor(ratio: number) {
    super();
    this.ratio = ratio < 0 ? 0 : ratio > 1 ? 1 : ratio;
    this.label = undefined;
    this.block = undefined;
    this.style = Style.none();
    // A colour rather than the terminal's reverse attribute, because the label
    // is drawn over the bar with the two swapped: `reverse` swapped is still
    // `reverse`, so a default of it would leave the label unreadable exactly
    // where it crosses the fill.
    this.fillStyle = Style.fore(Color.blue);
  }

  withLabel(label: string): Gauge {
    this.label = label;
    return this;
  }
  withBlock(block: Block): Gauge {
    this.block = block;
    return this;
  }
  withStyle(style: Style): Gauge {
    this.style = style;
    return this;
  }
  withFillStyle(style: Style): Gauge {
    this.fillStyle = style;
    return this;
  }

  render(s: Surface): void {
    let target = s;
    const block = this.block;
    if (block !== undefined) {
      block.render(s);
      target = s.sub(block.inner(s.area));
    }
    if (target.area.empty) return;

    const w = target.area.w;
    const eighths = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    const exact = this.ratio * w;
    const whole = Math.floor(exact);
    const part = Math.floor((exact - whole) * 8);

    const y = Math.floor(target.area.h / 2);
    // Three rectangles rather than a cell at a time: the filled run, the
    // eighth-block at its edge, and what is left.
    target.rect(0, 0, whole, target.area.h, "█", this.fillStyle);
    if (part > 0) target.rect(whole, 0, 1, target.area.h, eighths[part]!, this.fillStyle);
    const restAt = part > 0 ? whole + 1 : whole;
    target.rect(restAt, 0, w - restAt, target.area.h, " ", this.style);

    const label = this.label ?? `${Math.round(this.ratio * 100)}%`;
    const used = widthOf(label);
    const at = Math.floor((w - used) / 2);
    if (at < 0) return;
    // The label sits over the bar, so the part of it inside the filled section
    // is drawn in the background's colour and the rest in the bar's. Anything
    // else is unreadable at one end or the other.
    let x = at;
    for (const ch of label) {
      const filled = x < whole || (x === whole && part > 0);
      target.cell(x, y, ch, filled ? this.fillStyle.swapped() : this.fillStyle);
      x += widthOf(ch);
    }
  }
}

// -------------------------------------------------------------- scrollbar

/// The bar down the side of something longer than its area.
export class Scrollbar extends Widget {
  total: number;
  visible: number;
  offset: number;
  style: Style;
  thumbStyle: Style;
  track: string;
  thumb: string;
  horizontal: boolean;

  constructor(total: number, visible: number, offset: number) {
    super();
    this.total = total;
    this.visible = visible;
    this.offset = offset;
    this.style = Style.none();
    this.thumbStyle = Style.none();
    this.track = "│";
    this.thumb = "█";
    this.horizontal = false;
  }

  withStyle(style: Style): Scrollbar {
    this.style = style;
    return this;
  }
  withThumbStyle(style: Style): Scrollbar {
    this.thumbStyle = style;
    return this;
  }
  withHorizontal(on: boolean): Scrollbar {
    this.horizontal = on;
    if (on) this.track = "─";
    return this;
  }

  /// The offset a click at this position asks for, or -1 where the position is
  /// not on the bar. What dragging a thumb means: the fraction of the track
  /// under the pointer, times what there is to scroll.
  offsetAt(area: Rect, x: number, y: number): number {
    if (!area.contains(x, y)) return -1;
    const len = this.horizontal ? area.w : area.h;
    if (len <= 1 || this.total <= this.visible) return -1;
    const at = this.horizontal ? x - area.x : y - area.y;
    const want = Math.round((at * (this.total - this.visible)) / (len - 1));
    return Math.max(0, Math.min(this.total - this.visible, want));
  }

  render(s: Surface): void {
    const len = this.horizontal ? s.area.w : s.area.h;
    if (len <= 0) return;
    // Nothing to scroll is nothing to draw, rather than a full-length thumb
    // that looks like a control and is not one.
    if (this.total <= this.visible || this.total <= 0) return;

    for (let i = 0; i < len; i++) {
      if (this.horizontal) s.cell(i, 0, this.track, this.style);
      else s.cell(0, i, this.track, this.style);
    }

    let size = Math.max(1, Math.round((this.visible * len) / this.total));
    if (size > len) size = len;
    const span = this.total - this.visible;
    const at = span <= 0 ? 0 : Math.round((this.offset * (len - size)) / span);
    for (let i = 0; i < size; i++) {
      const p = at + i;
      if (p < 0 || p >= len) continue;
      if (this.horizontal) s.cell(p, 0, this.thumb, this.thumbStyle);
      else s.cell(0, p, this.thumb, this.thumbStyle);
    }
  }
}

// ------------------------------------------------------------- sparkline

/// One row of eighth-blocks, which is the most a number series can say in the
/// space a table cell gives it.
export class Sparkline extends Widget {
  data: number[];
  style: Style;
  max: number;

  constructor(data: number[]) {
    super();
    this.data = data;
    this.style = Style.none();
    this.max = 0;
  }

  withStyle(style: Style): Sparkline {
    this.style = style;
    return this;
  }
  withMax(max: number): Sparkline {
    this.max = max;
    return this;
  }

  render(s: Surface): void {
    const w = s.area.w;
    if (w === 0 || s.area.h === 0) return;
    const bars = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let top = this.max;
    if (top <= 0) {
      for (let i = 0; i < this.data.length; i++) top = Math.max(top, this.data[i]!);
    }
    if (top <= 0) return;
    // The last `w` samples, so a series longer than the area shows its end
    // rather than its beginning: what a sparkline is for is what just happened.
    const from = Math.max(0, this.data.length - w);
    for (let i = from; i < this.data.length; i++) {
      const v = Math.max(0, Math.min(top, this.data[i]!));
      const step = Math.round((v * 8) / top);
      s.cell(i - from, s.area.h - 1, bars[step]!, this.style);
    }
  }
}

// ------------------------------------------------------------- bar chart

export class Bar {
  readonly label: string;
  readonly value: number;

  constructor(label: string, value: number) {
    this.label = label;
    this.value = value;
  }
}

export class BarChart extends Widget {
  bars: Bar[];
  block: Block | undefined;
  style: Style;
  barWidth: number;
  gap: number;
  max: number;

  constructor(bars: Bar[]) {
    super();
    this.bars = bars;
    this.block = undefined;
    this.style = Style.none();
    this.barWidth = 3;
    this.gap = 1;
    this.max = 0;
  }

  withBlock(block: Block): BarChart {
    this.block = block;
    return this;
  }
  withStyle(style: Style): BarChart {
    this.style = style;
    return this;
  }
  withBarWidth(cells: number): BarChart {
    this.barWidth = cells < 1 ? 1 : cells;
    return this;
  }
  withGap(cells: number): BarChart {
    this.gap = cells < 0 ? 0 : cells;
    return this;
  }
  withMax(max: number): BarChart {
    this.max = max;
    return this;
  }

  render(s: Surface): void {
    let target = s;
    const block = this.block;
    if (block !== undefined) {
      block.render(s);
      target = s.sub(block.inner(s.area));
    }
    if (target.area.empty) return;

    const eighths = ["", "▁", "▂", "▃", "▄", "▅", "▆", "▇"];
    // The bottom row is the labels, so a bar and its name are read together.
    const h = target.area.h - 1;
    if (h <= 0) return;
    let top = this.max;
    if (top <= 0) {
      for (let i = 0; i < this.bars.length; i++) top = Math.max(top, this.bars[i]!.value);
    }
    if (top <= 0) return;

    let x = 0;
    for (let i = 0; i < this.bars.length; i++) {
      if (x >= target.area.w) break;
      const bar = this.bars[i]!;
      const exact = (Math.max(0, bar.value) * h * 8) / top;
      const whole = Math.floor(exact / 8);
      const part = Math.floor(exact - whole * 8);
      target.rect(x, h - whole, this.barWidth, whole, "█", this.style);
      if (part > 0 && whole < h) {
        target.rect(x, h - 1 - whole, this.barWidth, 1, eighths[part]!, this.style);
      }
      target.text(x, h, bar.label, this.style);
      x += this.barWidth + this.gap;
    }
  }
}

// ------------------------------------------------------------------ chart

/// A grid of braille dots over an area, four rows and two columns to the cell.
///
/// U+2800 plus a bit per dot, which is why a chart drawn this way has eight
/// times the vertical resolution of one drawn with blocks and no more cells to
/// diff. The bit order is the braille one and is not the reading order.
/// The eight dots of a braille cell, in the order the codepoint numbers them,
/// which is not the reading order: the first three go down the left column, the
/// next three down the right, and the last two are the bottom row.
const BRAILLE = [0x01, 0x08, 0x02, 0x10, 0x04, 0x20, 0x40, 0x80];

export class Canvas {
  readonly w: number;
  readonly h: number;
  // One byte per cell, because a braille cell is eight dots and that is the
  // whole of what a cell holds. A `number[]` would be eight bytes a cell and
  // carry the counting operations for an element type that needs none.
  #dots: Uint8Array;

  constructor(cellsWide: number, cellsHigh: number) {
    this.w = cellsWide * 2;
    this.h = cellsHigh * 4;
    this.#dots = new Uint8Array(cellsWide * cellsHigh);
  }

  plot(x: number, y: number): void {
    const px = Math.round(x);
    const py = Math.round(y);
    if (px < 0 || py < 0 || px >= this.w || py >= this.h) return;
    const cell = Math.floor(py / 4) * (this.w >> 1) + (px >> 1);
    // `BRAILLE` is a module constant, and that is not a style preference: the
    // table used to be an array literal written inside this method, so plotting
    // a dot allocated five arrays, and a chart that plots eighty thousand of
    // them a frame allocated four hundred thousand. Hoisting it took the plasma
    // benchmark from 361 frames a second to several thousand.
    const bit = BRAILLE[(py % 4) * 2 + (px % 2)]!;
    const at = this.#dots[cell]!;
    // A bitwise `or` rather than the divide-and-test: every one of these is
    // inside eight bits, so the 32-bit operators are exact here.
    if ((at & bit) === 0) this.#dots[cell] = at | bit;
  }

  /// A straight run between two dots, which is what a line series is made of.
  line(x0: number, y0: number, x1: number, y1: number): void {
    const steps = Math.max(Math.abs(x1 - x0), Math.abs(y1 - y0));
    if (steps === 0) {
      this.plot(x0, y0);
      return;
    }
    for (let i = 0; i <= steps; i++) {
      this.plot(x0 + ((x1 - x0) * i) / steps, y0 + ((y1 - y0) * i) / steps);
    }
  }

  render(s: Surface, style: Style): void {
    const cw = this.w >> 1;
    for (let i = 0; i < this.#dots.length; i++) {
      const bits = this.#dots[i]!;
      if (bits === 0) continue;
      // The codepoint straight through, because that is what it already is:
      // `String.fromCodePoint` here would allocate a one-character string per
      // plotted cell, every frame, and hand it back to be decoded.
      s.code(i % cw, Math.floor(i / cw), 0x2800 + bits, style);
    }
  }
}

/// What a point is drawn with.
///
/// `braille` is eight dots to the cell, so a series has four times the vertical
/// resolution of one drawn with characters and costs no more cells to diff.
/// The other two are a character per point, which is what a terminal that
/// renders braille poorly wants and what a sparse scatter reads better as.
export const Marker = { braille: 0, dot: 1, block: 2 };

export class Dataset {
  readonly name: string;
  readonly points: number[][];
  readonly style: Style;
  readonly marker: number;
  readonly scatter: boolean;

  constructor(
    name: string,
    points: number[][],
    style: Style,
    marker: number,
    scatter: boolean,
  ) {
    this.name = name;
    this.points = points;
    this.style = style;
    this.marker = marker;
    this.scatter = scatter;
  }

  static line(name: string, points: number[][], style: Style): Dataset {
    return new Dataset(name, points, style, Marker.braille, false);
  }
  static scatter(name: string, points: number[][], style: Style): Dataset {
    return new Dataset(name, points, style, Marker.braille, true);
  }
  /// The same two with a character per point rather than a braille dot.
  static dots(name: string, points: number[][], style: Style): Dataset {
    return new Dataset(name, points, style, Marker.dot, true);
  }
  static blocks(name: string, points: number[][], style: Style): Dataset {
    return new Dataset(name, points, style, Marker.block, false);
  }
}

export class Axis {
  readonly title: string;
  readonly min: number;
  readonly max: number;
  readonly labels: string[];
  readonly style: Style;

  constructor(title: string, min: number, max: number, labels: string[], style: Style) {
    this.title = title;
    this.min = min;
    this.max = max;
    this.labels = labels;
    this.style = style;
  }

  static of(min: number, max: number, labels: string[]): Axis {
    return new Axis("", min, max, labels, Style.none());
  }
}

/// Datasets over two axes, drawn with braille.
export class Chart extends Widget {
  datasets: Dataset[];
  x: Axis;
  y: Axis;
  block: Block | undefined;
  style: Style;
  legend: boolean;

  constructor(datasets: Dataset[], x: Axis, y: Axis) {
    super();
    this.datasets = datasets;
    this.x = x;
    this.y = y;
    this.block = undefined;
    this.style = Style.none();
    this.legend = true;
  }

  withBlock(block: Block): Chart {
    this.block = block;
    return this;
  }
  withStyle(style: Style): Chart {
    this.style = style;
    return this;
  }
  withLegend(on: boolean): Chart {
    this.legend = on;
    return this;
  }

  render(s: Surface): void {
    let target = s;
    const block = this.block;
    if (block !== undefined) {
      block.render(s);
      target = s.sub(block.inner(s.area));
    }
    if (target.area.empty) return;

    // The widest y label decides the gutter, and the x labels take the bottom
    // row: the plot is whatever is left, which is how a chart stays readable in
    // a pane it did not choose the size of.
    let gutter = 0;
    for (let i = 0; i < this.y.labels.length; i++) {
      gutter = Math.max(gutter, widthOf(this.y.labels[i]!));
    }
    const bottom = this.x.labels.length > 0 ? 1 : 0;
    const plotW = target.area.w - gutter - 1;
    const plotH = target.area.h - bottom;
    if (plotW <= 0 || plotH <= 0) return;

    const plot = target.sub(
      new Rect(target.area.x + gutter + 1, target.area.y, plotW, plotH),
    );

    const xs = this.x.max - this.x.min;
    const ys = this.y.max - this.y.min;
    if (xs <= 0 || ys <= 0) return;

    // One canvas per dataset, because a canvas has one style: two series
    // sharing a cell would otherwise both be drawn in whichever colour was
    // last. The later dataset wins the cell, which is what a legend is for.
    for (let d = 0; d < this.datasets.length; d++) {
      const set = this.datasets[d]!;
      // A character marker draws at cell resolution and has no canvas at all;
      // braille draws at eight dots to the cell and needs one.
      const dotted = set.marker !== Marker.braille;
      const glyph = set.marker === Marker.dot ? "•" : "█";
      const canvas = dotted ? undefined : new Canvas(plotW, plotH);
      const w = dotted ? plotW : canvas!.w;
      const h = dotted ? plotH : canvas!.h;
      let px = 0;
      let py = 0;
      let have = false;
      for (let i = 0; i < set.points.length; i++) {
        const p = set.points[i]!;
        const cx = ((p[0]! - this.x.min) / xs) * (w - 1);
        const cy = (1 - (p[1]! - this.y.min) / ys) * (h - 1);
        if (canvas !== undefined) {
          if (set.scatter || !have) canvas.plot(cx, cy);
          else canvas.line(px, py, cx, cy);
        } else if (set.scatter || !have) {
          plot.cell(Math.round(cx), Math.round(cy), glyph, set.style);
        } else {
          // The same walk `Canvas.line` does, one cell at a time.
          const steps = Math.max(Math.abs(cx - px), Math.abs(cy - py));
          for (let k = 0; k <= steps; k++) {
            const t = steps === 0 ? 0 : k / steps;
            plot.cell(
              Math.round(px + (cx - px) * t),
              Math.round(py + (cy - py) * t),
              glyph,
              set.style,
            );
          }
        }
        px = cx;
        py = cy;
        have = true;
      }
      if (canvas !== undefined) canvas.render(plot, set.style);
    }

    for (let i = 0; i < this.y.labels.length; i++) {
      const at =
        this.y.labels.length === 1
          ? 0
          : Math.round((i * (plotH - 1)) / (this.y.labels.length - 1));
      target.aligned(plotH - 1 - at, this.y.labels[i]!, this.y.style, Align.right, gutter);
    }
    for (let i = 0; i < this.x.labels.length; i++) {
      const label = this.x.labels[i]!;
      const at =
        this.x.labels.length === 1
          ? 0
          : Math.round((i * (plotW - widthOf(label))) / (this.x.labels.length - 1));
      target.text(gutter + 1 + at, plotH, label, this.x.style);
    }

    if (!this.legend) return;
    for (let d = 0; d < this.datasets.length; d++) {
      const set = this.datasets[d]!;
      if (set.name === "") continue;
      const used = widthOf(set.name);
      plot.text(plot.area.w - used, d, set.name, set.style);
    }
  }
}

// ---------------------------------------------------------------- spinner

/// A turning thing, for work whose end is not known.
///
/// Advanced by seconds and not by frames, so it turns at the rate it was given
/// whatever the loop is doing: a spinner stepped once a frame speeds up when
/// the machine is idle and stalls when it is not, which is the opposite of what
/// it is there to say.
export class Spinner extends Widget {
  frames: string[];
  style: Style;
  /// Turns per second.
  rate: number;
  #at: number;

  constructor(frames: string[], rate: number) {
    super();
    this.frames = frames;
    this.style = Style.none();
    this.rate = rate;
    this.#at = 0;
  }

  static dots(): Spinner {
    return new Spinner(["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"], 1.2);
  }
  static line(): Spinner {
    return new Spinner(["|", "/", "-", "\\"], 1.0);
  }
  static bar(): Spinner {
    return new Spinner(["▁", "▃", "▄", "▅", "▆", "▇", "▆", "▅", "▄", "▃"], 1.0);
  }
  static circle(): Spinner {
    return new Spinner(["◐", "◓", "◑", "◒"], 0.8);
  }
  static arrow(): Spinner {
    return new Spinner(["←", "↖", "↑", "↗", "→", "↘", "↓", "↙"], 0.7);
  }

  withStyle(style: Style): Spinner {
    this.style = style;
    return this;
  }
  withRate(turnsPerSecond: number): Spinner {
    this.rate = turnsPerSecond;
    return this;
  }

  advance(dt: number): Spinner {
    this.#at = (this.#at + dt * this.rate) % 1;
    return this;
  }

  get frame(): string {
    if (this.frames.length === 0) return " ";
    const i = Math.floor(this.#at * this.frames.length) % this.frames.length;
    return this.frames[i]!;
  }

  render(s: Surface): void {
    s.text(0, 0, this.frame, this.style);
  }
}

// ------------------------------------------------------------------- tabs

export class Tabs extends Widget {
  titles: string[];
  selected: number;
  block: Block | undefined;
  style: Style;
  highlight: Style;
  divider: string;

  constructor(titles: string[], selected: number) {
    super();
    this.titles = titles;
    this.selected = selected;
    this.block = undefined;
    this.style = Style.none();
    this.highlight = Style.none().bold().reverse();
    this.divider = "│";
  }

  withBlock(block: Block): Tabs {
    this.block = block;
    return this;
  }
  withStyle(style: Style): Tabs {
    this.style = style;
    return this;
  }
  withHighlight(style: Style): Tabs {
    this.highlight = style;
    return this;
  }

  inner(area: Rect): Rect {
    return this.block === undefined ? area : this.block.inner(area);
  }

  /// Which tab is under a screen position, or -1. The same walk `render` does,
  /// so a title's width and its hit area cannot come apart.
  indexAt(area: Rect, x: number, y: number): number {
    const inner = this.inner(area);
    if (!inner.contains(x, y) || y !== inner.y) return -1;
    const at = x - inner.x;
    let cursor = 0;
    for (let i = 0; i < this.titles.length; i++) {
      const w = widthOf(` ${this.titles[i]!} `);
      if (at >= cursor && at < cursor + w) return i;
      cursor += w;
      if (i + 1 < this.titles.length) cursor += widthOf(this.divider);
    }
    return -1;
  }

  render(s: Surface): void {
    let target = s;
    const block = this.block;
    if (block !== undefined) {
      block.render(s);
      target = s.sub(block.inner(s.area));
    }
    if (target.area.empty) return;

    let x = 0;
    for (let i = 0; i < this.titles.length; i++) {
      if (x >= target.area.w) break;
      const style = i === this.selected ? this.highlight : this.style;
      x += target.text(x, 0, ` ${this.titles[i]!} `, style);
      if (i + 1 < this.titles.length) x += target.text(x, 0, this.divider, this.style);
    }
  }
}
