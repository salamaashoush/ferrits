// --------------------------------------------------------------------- Color

// 0xRRGGBBAA in one number, which is the order `runtime/ray.c` packs and
// unpacks and the order CSS writes. There is one field rather than four,
// because four fields and a packed form beside them is two truths about one
// colour and they drift; the components are computed.
//
// Arithmetic rather than shifts: `255 << 24` is negative in JavaScript's 32-bit
// bitwise operators and the compiler's `number` is an `i64` or a `double`, so
// multiplying is both exact and the same on either representation.
export class Color {
  rgba: number;

  constructor(r = 0, g = 0, b = 0, a = 255) {
    this.rgba = r * 16777216 + g * 65536 + b * 256 + a;
  }

  static of(rgba: number): Color {
    const c = new Color();
    c.rgba = rgba;
    return c;
  }

  /// `#rrggbb` or `#rrggbbaa`, which is how a designer hands over a colour.
  static hex(text: string): Color {
    const s = text.charAt(0) === "#" ? text.slice(1) : text;
    const n = Number.parseInt(s, 16);
    return Color.of(s.length <= 6 ? n * 256 + 255 : n);
  }

  get r(): number { return Math.floor(this.rgba / 16777216) % 256; }
  get g(): number { return Math.floor(this.rgba / 65536) % 256; }
  get b(): number { return Math.floor(this.rgba / 256) % 256; }
  get a(): number { return this.rgba % 256; }

  withAlpha(a: number): Color {
    return new Color(this.r, this.g, this.b, a);
  }

  /// The same colour at a fraction of its opacity, which is what raylib's
  /// `Fade` does without a round trip through C.
  fade(alpha: number): Color {
    return new Color(this.r, this.g, this.b, Math.round(255 * alpha));
  }

  lerp(o: Color, t: number): Color {
    return new Color(
      Math.round(this.r + (o.r - this.r) * t),
      Math.round(this.g + (o.g - this.g) * t),
      Math.round(this.b + (o.b - this.b) * t),
      Math.round(this.a + (o.a - this.a) * t),
    );
  }

  /// Multiplied channel by channel, which is what a tint is.
  tint(o: Color): Color {
    return new Color(
      Math.round((this.r * o.r) / 255),
      Math.round((this.g * o.g) / 255),
      Math.round((this.b * o.b) / 255),
      Math.round((this.a * o.a) / 255),
    );
  }

  brightness(f: number): Color {
    const k = f < -1 ? -1 : f > 1 ? 1 : f;
    const at = (c: number): number => {
      const v = k < 0 ? c * (1 + k) : c + (255 - c) * k;
      return Math.round(v < 0 ? 0 : v > 255 ? 255 : v);
    };
    return new Color(at(this.r), at(this.g), at(this.b), this.a);
  }

  toString(): string {
    return `rgba(${this.r}, ${this.g}, ${this.b}, ${this.a / 255})`;
  }
}

// raylib's own palette, by the names its documentation uses.
export const LIGHTGRAY = new Color(200, 200, 200, 255);
export const GRAY = new Color(130, 130, 130, 255);
export const DARKGRAY = new Color(80, 80, 80, 255);
export const YELLOW = new Color(253, 249, 0, 255);
export const GOLD = new Color(255, 203, 0, 255);
export const ORANGE = new Color(255, 161, 0, 255);
export const PINK = new Color(255, 109, 194, 255);
export const RED = new Color(230, 41, 55, 255);
export const MAROON = new Color(190, 33, 55, 255);
export const GREEN = new Color(0, 228, 48, 255);
export const LIME = new Color(0, 158, 47, 255);
export const DARKGREEN = new Color(0, 117, 44, 255);
export const SKYBLUE = new Color(102, 191, 255, 255);
export const BLUE = new Color(0, 121, 241, 255);
export const DARKBLUE = new Color(0, 82, 172, 255);
export const PURPLE = new Color(200, 122, 255, 255);
export const VIOLET = new Color(135, 60, 190, 255);
export const DARKPURPLE = new Color(112, 31, 126, 255);
export const BEIGE = new Color(211, 176, 131, 255);
export const BROWN = new Color(127, 106, 79, 255);
export const DARKBROWN = new Color(76, 63, 47, 255);
export const WHITE = new Color(255, 255, 255, 255);
export const BLACK = new Color(0, 0, 0, 255);
export const BLANK = new Color(0, 0, 0, 0);
export const MAGENTA = new Color(255, 0, 255, 255);
export const RAYWHITE = new Color(245, 245, 245, 255);
