// Colour, the style bits, and text that carries them.

import {
  STYLE_BOLD,
  STYLE_DIM,
  STYLE_ITALIC,
  STYLE_UNDERLINE,
  STYLE_UNDERLINE_2,
  STYLE_BLINK,
  STYLE_REVERSE,
  STYLE_STRIKEOUT,
  STYLE_OVERLINE,
  STYLE_INVISIBLE,
  COLOR_BLACK,
  widthOf,
} from "ferrits:tui";

/// Setting one bit of an attribute word.
///
/// Not `|`. TypeScript's bitwise operators work on 32-bit integers, and four of
/// the attributes sit above that: `0xff0000 | STYLE_STRIKEOUT` is 0xff0000 and
/// `x | STYLE_DIM` is negative. Doubles hold every one of these exactly, so the
/// arithmetic is the correct spelling and the operator is the wrong one.
function withBit(word: number, bit: number): number {
  return Math.floor(word / bit) % 2 === 1 ? word : word + bit;
}

/// A 24-bit colour. Zero is the terminal's own, which is what leaves a
/// background alone, so black has a name of its own.
export function rgb(r: number, g: number, b: number): number {
  return (r & 0xff) * 65536 + (g & 0xff) * 256 + (b & 0xff);
}

/// A handful of names, as RGB rather than as ANSI indices: the output mode is
/// truecolor, where the low 24 bits are the colour itself and an index would be
/// a dark red. A terminal that cannot do 24 bits renders the nearest it has.
export const Color = {
  reset: 0,
  black: COLOR_BLACK,
  red: rgb(0xd7, 0x3a, 0x49),
  green: rgb(0x4c, 0xaf, 0x50),
  yellow: rgb(0xe5, 0xc0, 0x7b),
  blue: rgb(0x61, 0xaf, 0xef),
  magenta: rgb(0xc6, 0x78, 0xdd),
  cyan: rgb(0x56, 0xb6, 0xc2),
  white: rgb(0xd0, 0xd0, 0xd0),
  grey: rgb(0x80, 0x80, 0x80),
  darkGrey: rgb(0x3a, 0x3a, 0x3a),
};

/// A foreground, a background, and the attributes folded into the foreground
/// the way termbox reads them.
///
/// Immutable: every method answers a new one, so a style held on a widget
/// cannot be changed by a caller that derived from it.
export class Style {
  readonly fg: number;
  readonly bg: number;

  constructor(fg: number, bg: number) {
    this.fg = fg;
    this.bg = bg;
  }

  static none(): Style {
    return new Style(0, 0);
  }
  static of(fg: number, bg: number): Style {
    return new Style(fg, bg);
  }
  static fore(fg: number): Style {
    return new Style(fg, 0);
  }

  on(bg: number): Style {
    return new Style(this.fg, bg);
  }

  /// The two the other way round, which is what text drawn over a filled bar
  /// needs: the character in the background's colour so it reads against what
  /// is behind it.
  swapped(): Style {
    return new Style(this.bg, this.fg);
  }
  colour(fg: number): Style {
    return new Style(fg + this.#attrs(), this.bg);
  }

  #attrs(): number {
    // Everything above the 24 bits of colour.
    return this.fg - (this.fg % 16777216);
  }

  bold(): Style {
    return new Style(withBit(this.fg, STYLE_BOLD), this.bg);
  }
  dim(): Style {
    return new Style(withBit(this.fg, STYLE_DIM), this.bg);
  }
  italic(): Style {
    return new Style(withBit(this.fg, STYLE_ITALIC), this.bg);
  }
  underline(): Style {
    return new Style(withBit(this.fg, STYLE_UNDERLINE), this.bg);
  }
  doubleUnderline(): Style {
    return new Style(withBit(this.fg, STYLE_UNDERLINE_2), this.bg);
  }
  blink(): Style {
    return new Style(withBit(this.fg, STYLE_BLINK), this.bg);
  }
  reverse(): Style {
    return new Style(withBit(this.fg, STYLE_REVERSE), this.bg);
  }
  strikeout(): Style {
    return new Style(withBit(this.fg, STYLE_STRIKEOUT), this.bg);
  }
  overline(): Style {
    return new Style(withBit(this.fg, STYLE_OVERLINE), this.bg);
  }
  invisible(): Style {
    return new Style(withBit(this.fg, STYLE_INVISIBLE), this.bg);
  }
}

/// A run of text in one style, which is the unit a renderer actually emits.
export class Span {
  readonly text: string;
  readonly style: Style;

  constructor(text: string, style: Style) {
    this.text = text;
    this.style = style;
  }

  static raw(text: string): Span {
    return new Span(text, Style.none());
  }

  /// The columns this takes, which is not its length: a CJK glyph is two
  /// columns, a family emoji is two, and a combining mark is none.
  get width(): number {
    return widthOf(this.text);
  }
}

/// One line of spans. Where a widget takes text, it takes these.
export class Line {
  readonly spans: Span[];

  constructor(spans: Span[]) {
    this.spans = spans;
  }

  static raw(text: string): Line {
    return new Line([Span.raw(text)]);
  }
  static styled(text: string, style: Style): Line {
    return new Line([new Span(text, style)]);
  }

  get width(): number {
    let n = 0;
    for (let i = 0; i < this.spans.length; i++) n += this.spans[i]!.width;
    return n;
  }

  get text(): string {
    let s = "";
    for (let i = 0; i < this.spans.length; i++) s += this.spans[i]!.text;
    return s;
  }
}

/// Where a line sits in the width it was given.
export const Align = { left: 0, centre: 1, right: 2 };
