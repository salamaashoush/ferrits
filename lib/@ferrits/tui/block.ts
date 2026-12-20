// The base every widget shares, and the box most of them sit in.
//
// Its own file so that `dialog.ts` can have a `Block` without importing
// `widgets.ts`, which re-exports `dialog.ts`: the cycle that produced is a
// compile error naming both files, which is the right answer and not one worth
// working around with a duplicate border.
import { widthOf } from "ferrits:tui";
import { Rect } from "./geometry.ts";
import { Align, Line, Style } from "./style.ts";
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
