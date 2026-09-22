// CSS colours, as the 2D context reads and writes them.
//
// What crosses to the shim is one number, `AARRGGBB`, because that is what
// Skia's `SkColor` is. Everything the grammar allows is read here: the named
// colours, the hex forms, `rgb()` and `hsl()` and `hwb()` in both the comma
// and the space syntax, `lab()`, `lch()`, `oklab()`, `oklch()` and
// `color()` over the predefined spaces. A colour outside sRGB is clipped
// into it, the canvas being sRGB.

/// The colour as `AARRGGBB`, or -1 for a string the grammar does not allow,
/// which the standard says leaves the style as it was.
export function parseColour(value: string): number {
  const text = value.trim().toLowerCase();
  if (text.length === 0) return -1;
  if (text.charCodeAt(0) === 35) return hex(text.slice(1));
  const open = text.indexOf("(");
  if (open < 0) {
    const named = NAMED[text];
    return named === undefined ? -1 : named;
  }
  if (!text.endsWith(")")) return -1;
  const name = text.slice(0, open).trim();
  if (name === "color") return parseColorFunction(text);
  const args = readArguments(text.slice(open + 1, text.length - 1));
  if (args === null) return -1;
  switch (name) {
    case "rgb": case "rgba": return rgb(args);
    case "hsl": case "hsla": return hsl(args);
    case "hwb": return hwb(args);
    case "lab": return lab(args, false);
    case "lch": return lab(args, true);
    case "oklab": return oklab(args, false);
    case "oklch": return oklab(args, true);
    default: return -1;
  }
}

/// The standard's serialisation of a colour: `#rrggbb` where it is opaque,
/// and `rgba(r, g, b, a)` where it is not, with the alpha as the shortest
/// decimal that comes back to the same eight bits.
export function serialiseColour(argb: number): string {
  const a = Math.floor(argb / 0x1000000) & 0xff;
  const r = Math.floor(argb / 0x10000) & 0xff;
  const g = Math.floor(argb / 0x100) & 0xff;
  const b = argb & 0xff;
  if (a === 255) {
    return "#" + (r * 0x10000 + g * 0x100 + b).toString(16).padStart(6, "0");
  }
  return "rgba(" + r + ", " + g + ", " + b + ", " + alphaText(a) + ")";
}

function alphaText(a: number): string {
  if (a === 0) return "0";
  for (let digits = 1; digits < 6; digits++) {
    const text = (a / 255).toFixed(digits);
    if (Math.round(Number.parseFloat(text) * 255) === a) return trimZeros(text);
  }
  return trimZeros((a / 255).toFixed(6));
}

function trimZeros(text: string): string {
  let end = text.length;
  while (end > 0 && text.charCodeAt(end - 1) === 48) end--;
  if (end > 0 && text.charCodeAt(end - 1) === 46) end--;
  return text.slice(0, end);
}

function pack(r: number, g: number, b: number, a: number): number {
  const channel = (v: number): number => {
    if (!(v > 0)) return 0;
    if (v >= 1) return 255;
    return Math.round(v * 255);
  };
  return channel(a) * 0x1000000 + channel(r) * 0x10000 + channel(g) * 0x100 + channel(b);
}

function hexDigit(code: number): number {
  if (code >= 48 && code <= 57) return code - 48;
  if (code >= 97 && code <= 102) return code - 87;
  return -1;
}

function hex(digits: string): number {
  const n = digits.length;
  if (n !== 3 && n !== 4 && n !== 6 && n !== 8) return -1;
  const values: number[] = [];
  for (let i = 0; i < n; i++) {
    const d = hexDigit(digits.charCodeAt(i));
    if (d < 0) return -1;
    values.push(d);
  }
  if (n <= 4) {
    const a = n === 4 ? values[3]! * 17 : 255;
    return a * 0x1000000 + values[0]! * 17 * 0x10000 + values[1]! * 17 * 0x100 + values[2]! * 17;
  }
  const byte = (i: number): number => values[i]! * 16 + values[i + 1]!;
  const a = n === 8 ? byte(6) : 255;
  return a * 0x1000000 + byte(0) * 0x10000 + byte(2) * 0x100 + byte(4);
}

/// One argument of a colour function: a number, a percentage, an angle, or
/// `none`, which every component may be and which reads as zero.
interface Arg {
  value: number;
  unit: string;
}

/// The arguments and whether the alpha was given, split on commas, spaces
/// and the slash. The two syntaxes are not mixed: a list with a comma in it
/// is the legacy one and may not also carry a slash.
interface Args {
  items: Arg[];
  alpha: Arg | null;
  legacy: boolean;
}

function readArguments(text: string): Args | null {
  const words: string[] = [];
  let legacy = false;
  let commas = 0;
  let slashAt = -1;
  let current = "";
  const flush = (): void => {
    if (current.length > 0) words.push(current);
    current = "";
  };
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c === 44) {
      if (slashAt >= 0) return null;
      legacy = true;
      commas++;
      flush();
    } else if (c === 47) {
      if (legacy || slashAt >= 0) return null;
      flush();
      slashAt = words.length;
    } else if (c === 32 || c === 9 || c === 10 || c === 13) {
      flush();
    } else {
      current += text[i]!;
    }
  }
  flush();
  // The legacy syntax separates every argument with a comma.
  if (legacy && commas !== words.length - 1) return null;
  const items: Arg[] = [];
  for (const word of words) {
    const arg = readArg(word);
    if (arg === null) return null;
    items.push(arg);
  }
  let alpha: Arg | null = null;
  if (slashAt >= 0) {
    if (items.length !== slashAt + 1) return null;
    alpha = items.pop()!;
  } else if (legacy && items.length === 4) {
    alpha = items.pop()!;
  }
  return { items, alpha, legacy };
}

function readArg(word: string): Arg | null {
  if (word === "none") return { value: 0, unit: "none" };
  let end = 0;
  while (end < word.length) {
    const c = word.charCodeAt(end);
    const numeric = (c >= 48 && c <= 57) || c === 46 || c === 43 || c === 45
      || ((c === 101 || c === 69) && end > 0 && end + 1 < word.length);
    if (!numeric) break;
    end++;
  }
  if (end === 0) return null;
  const value = Number(word.slice(0, end));
  if (!Number.isFinite(value)) return null;
  const unit = word.slice(end);
  if (unit !== "" && unit !== "%" && unit !== "deg" && unit !== "rad" && unit !== "grad"
      && unit !== "turn") {
    return null;
  }
  return { value, unit };
}

/// A component that is a number or a percentage, as a fraction of `full`.
function scaled(arg: Arg, full: number, percent: number): number {
  if (arg.unit === "%") return arg.value / 100 * percent / full;
  if (arg.unit === "" || arg.unit === "none") return arg.value / full;
  return Number.NaN;
}

function alphaOf(arg: Arg | null): number {
  if (arg === null) return 1;
  if (arg.unit === "%") return arg.value / 100;
  if (arg.unit === "" || arg.unit === "none") return arg.value;
  return Number.NaN;
}

function hue(arg: Arg): number {
  switch (arg.unit) {
    case "": case "deg": case "none": return arg.value;
    case "rad": return arg.value * 180 / Math.PI;
    case "grad": return arg.value * 0.9;
    case "turn": return arg.value * 360;
    default: return Number.NaN;
  }
}

function finish(r: number, g: number, b: number, a: number): number {
  if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b) || Number.isNaN(a)) return -1;
  return pack(r, g, b, a);
}

function rgb(args: Args): number {
  const [r, g, b] = args.items;
  if (args.items.length !== 3 || r === undefined || g === undefined || b === undefined) return -1;
  // The legacy syntax does not mix numbers and percentages.
  if (args.legacy && ((r.unit === "%") !== (g.unit === "%") || (g.unit === "%") !== (b.unit === "%"))) {
    return -1;
  }
  return finish(scaled(r, 255, 255), scaled(g, 255, 255), scaled(b, 255, 255), alphaOf(args.alpha));
}

function hslToRgb(h: number, s: number, l: number): number[] {
  const turn = ((h % 360) + 360) % 360;
  const f = (n: number): number => {
    const k = (n + turn / 30) % 12;
    const a = s * Math.min(l, 1 - l);
    return l - a * Math.max(-1, Math.min(k - 3, 9 - k, 1));
  };
  return [f(0), f(8), f(4)];
}

function hsl(args: Args): number {
  const [h, s, l] = args.items;
  if (args.items.length !== 3 || h === undefined || s === undefined || l === undefined) return -1;
  if (args.legacy && (s.unit !== "%" || l.unit !== "%")) return -1;
  const rgbs = hslToRgb(hue(h), scaled(s, 100, 100), scaled(l, 100, 100));
  return finish(rgbs[0]!, rgbs[1]!, rgbs[2]!, alphaOf(args.alpha));
}

function hwb(args: Args): number {
  const [h, w, bl] = args.items;
  if (args.legacy || args.items.length !== 3 || h === undefined || w === undefined || bl === undefined) {
    return -1;
  }
  let white = scaled(w, 100, 100);
  let black = scaled(bl, 100, 100);
  if (white + black >= 1) {
    const grey = white / (white + black);
    return finish(grey, grey, grey, alphaOf(args.alpha));
  }
  const base = hslToRgb(hue(h), 1, 0.5);
  const f = (v: number): number => v * (1 - white - black) + white;
  return finish(f(base[0]!), f(base[1]!), f(base[2]!), alphaOf(args.alpha));
}

// ---- the spaces beyond sRGB -------------------------------------------
//
// The matrices are the ones CSS Color 4's own sample code carries, so a
// colour here converts to the same sRGB a browser converts it to.

function multiply(m: number[], v: number[]): number[] {
  return [
    m[0]! * v[0]! + m[1]! * v[1]! + m[2]! * v[2]!,
    m[3]! * v[0]! + m[4]! * v[1]! + m[5]! * v[2]!,
    m[6]! * v[0]! + m[7]! * v[1]! + m[8]! * v[2]!,
  ];
}

const XYZ_TO_LINEAR_SRGB = [
  3.2409699419045226, -1.537383177570094, -0.4986107602930034,
  -0.9692436362808796, 1.8759675015077202, 0.04155505740717559,
  0.05563007969699366, -0.20397695888897652, 1.0569715142428786,
];

const D50_TO_D65 = [
  0.955473421488075, -0.02309845494876471, 0.06325924320057072,
  -0.0283697093338637, 1.0099953980813041, 0.021041441191917323,
  0.012314014864481998, -0.020507649298898964, 1.330365926242124,
];

const P3_TO_XYZ = [
  0.4865709486482162, 0.26566769316909306, 0.1982172852343625,
  0.2289745640697488, 0.6917385218365064, 0.079286914093745,
  0, 0.04511338185890264, 1.043944368900976,
];

const A98_TO_XYZ = [
  0.5766690429101305, 0.1855582379065463, 0.1882286462349947,
  0.29734497525053605, 0.6273635662554661, 0.07529145849399788,
  0.02703136138641234, 0.07068885253582723, 0.9913375368376388,
];

const REC2020_TO_XYZ = [
  0.6369580483012914, 0.14461690358620832, 0.1688809751641721,
  0.2627002120112671, 0.6779980715188708, 0.05930171646986196,
  0, 0.028072693049087428, 1.060985057710791,
];

const PROPHOTO_TO_XYZ_D50 = [
  0.7977604896723027, 0.13518583717574031, 0.0313493495815248,
  0.2880711282292934, 0.7118432178101014, 0.00008565396060525902,
  0, 0, 0.8251046025104601,
];

function srgbDecode(v: number): number {
  const a = Math.abs(v);
  return a <= 0.04045 ? v / 12.92 : Math.sign(v) * Math.pow((a + 0.055) / 1.055, 2.4);
}

function srgbEncode(v: number): number {
  const a = Math.abs(v);
  return a <= 0.0031308 ? v * 12.92 : Math.sign(v) * (1.055 * Math.pow(a, 1 / 2.4) - 0.055);
}

/// XYZ under D65 to the canvas's sRGB, clipped.
function fromXyz(xyz: number[], alpha: number): number {
  const linear = multiply(XYZ_TO_LINEAR_SRGB, xyz);
  return finish(srgbEncode(linear[0]!), srgbEncode(linear[1]!), srgbEncode(linear[2]!), alpha);
}

function lab(args: Args, polar: boolean): number {
  const [l, x, y] = args.items;
  if (args.legacy || args.items.length !== 3 || l === undefined || x === undefined || y === undefined) {
    return -1;
  }
  const lightness = scaled(l, 1, 100);
  let a: number, b: number;
  if (polar) {
    const chroma = scaled(x, 1, 150);
    const h = hue(y) * Math.PI / 180;
    a = chroma * Math.cos(h);
    b = chroma * Math.sin(h);
  } else {
    a = scaled(x, 1, 125);
    b = scaled(y, 1, 125);
  }
  const kappa = 24389 / 27, epsilon = 216 / 24389;
  const f1 = (lightness + 16) / 116;
  const f0 = a / 500 + f1;
  const f2 = f1 - b / 200;
  const cube = (v: number): number => v * v * v;
  const xr = cube(f0) > epsilon ? cube(f0) : (116 * f0 - 16) / kappa;
  const yr = lightness > kappa * epsilon ? cube(f1) : lightness / kappa;
  const zr = cube(f2) > epsilon ? cube(f2) : (116 * f2 - 16) / kappa;
  const d50 = [xr * 0.3457 / 0.3585, yr, zr * (1 - 0.3457 - 0.3585) / 0.3585];
  return fromXyz(multiply(D50_TO_D65, d50), alphaOf(args.alpha));
}

function oklab(args: Args, polar: boolean): number {
  const [l, x, y] = args.items;
  if (args.legacy || args.items.length !== 3 || l === undefined || x === undefined || y === undefined) {
    return -1;
  }
  const lightness = scaled(l, 1, 1);
  let a: number, b: number;
  if (polar) {
    const chroma = scaled(x, 1, 0.4);
    const h = hue(y) * Math.PI / 180;
    a = chroma * Math.cos(h);
    b = chroma * Math.sin(h);
  } else {
    a = scaled(x, 1, 0.4);
    b = scaled(y, 1, 0.4);
  }
  const l1 = lightness + 0.3963377774 * a + 0.2158037573 * b;
  const m1 = lightness - 0.1055613458 * a - 0.0638541728 * b;
  const s1 = lightness - 0.0894841775 * a - 1.2914855480 * b;
  const lc = l1 * l1 * l1, mc = m1 * m1 * m1, sc = s1 * s1 * s1;
  const r = 4.0767416621 * lc - 3.3077115913 * mc + 0.2309699292 * sc;
  const g = -1.2684380046 * lc + 2.6097574011 * mc - 0.3413193965 * sc;
  const bl = -0.0041960863 * lc - 0.7034186147 * mc + 1.7076147010 * sc;
  return finish(srgbEncode(r), srgbEncode(g), srgbEncode(bl), alphaOf(args.alpha));
}

/// `color(<space> r g b [/ a])`, which `readArguments` cannot split because
/// its first word is a name rather than a number.
function parseColorFunction(text: string): number {
  const at = text.indexOf("(");
  const rest = text.slice(at + 1, text.length - 1).trim();
  let end = 0;
  while (end < rest.length && rest.charCodeAt(end) !== 32) end++;
  const space = rest.slice(0, end);
  const args = readArguments(rest.slice(end));
  if (args === null || args.legacy || args.items.length !== 3) return -1;
  const c = args.items.map(arg => scaled(arg, 1, 1));
  const alpha = alphaOf(args.alpha);
  const decoded = (f: (v: number) => number): number[] => [f(c[0]!), f(c[1]!), f(c[2]!)];
  switch (space) {
    case "srgb": return finish(c[0]!, c[1]!, c[2]!, alpha);
    case "srgb-linear":
      return finish(srgbEncode(c[0]!), srgbEncode(c[1]!), srgbEncode(c[2]!), alpha);
    case "display-p3": return fromXyz(multiply(P3_TO_XYZ, decoded(srgbDecode)), alpha);
    case "a98-rgb":
      return fromXyz(multiply(A98_TO_XYZ,
        decoded(v => Math.sign(v) * Math.pow(Math.abs(v), 563 / 256))), alpha);
    case "rec2020": {
      const alpha2020 = 1.09929682680944, beta = 0.018053968510807;
      return fromXyz(multiply(REC2020_TO_XYZ, decoded(v => {
        const a = Math.abs(v);
        return a < beta * 4.5 ? v / 4.5
          : Math.sign(v) * Math.pow((a + alpha2020 - 1) / alpha2020, 1 / 0.45);
      })), alpha);
    }
    case "prophoto-rgb":
      return fromXyz(multiply(D50_TO_D65, multiply(PROPHOTO_TO_XYZ_D50, decoded(v => {
        const a = Math.abs(v);
        return a <= 16 / 512 ? v / 16 : Math.sign(v) * Math.pow(a, 1.8);
      }))), alpha);
    case "xyz": case "xyz-d65": return fromXyz(c, alpha);
    case "xyz-d50": return fromXyz(multiply(D50_TO_D65, c), alpha);
    default: return -1;
  }
}

/// CSS's named colours, all 148 of them and `transparent`.
const NAMED: Record<string, number> = {
  transparent: 0x00000000,
  aliceblue: 0xfff0f8ff, antiquewhite: 0xfffaebd7, aqua: 0xff00ffff,
  aquamarine: 0xff7fffd4, azure: 0xfff0ffff, beige: 0xfff5f5dc, bisque: 0xffffe4c4,
  black: 0xff000000, blanchedalmond: 0xffffebcd, blue: 0xff0000ff,
  blueviolet: 0xff8a2be2, brown: 0xffa52a2a, burlywood: 0xffdeb887,
  cadetblue: 0xff5f9ea0, chartreuse: 0xff7fff00, chocolate: 0xffd2691e,
  coral: 0xffff7f50, cornflowerblue: 0xff6495ed, cornsilk: 0xfffff8dc,
  crimson: 0xffdc143c, cyan: 0xff00ffff, darkblue: 0xff00008b, darkcyan: 0xff008b8b,
  darkgoldenrod: 0xffb8860b, darkgray: 0xffa9a9a9, darkgreen: 0xff006400,
  darkgrey: 0xffa9a9a9, darkkhaki: 0xffbdb76b, darkmagenta: 0xff8b008b,
  darkolivegreen: 0xff556b2f, darkorange: 0xffff8c00, darkorchid: 0xff9932cc,
  darkred: 0xff8b0000, darksalmon: 0xffe9967a, darkseagreen: 0xff8fbc8f,
  darkslateblue: 0xff483d8b, darkslategray: 0xff2f4f4f, darkslategrey: 0xff2f4f4f,
  darkturquoise: 0xff00ced1, darkviolet: 0xff9400d3, deeppink: 0xffff1493,
  deepskyblue: 0xff00bfff, dimgray: 0xff696969, dimgrey: 0xff696969,
  dodgerblue: 0xff1e90ff, firebrick: 0xffb22222, floralwhite: 0xfffffaf0,
  forestgreen: 0xff228b22, fuchsia: 0xffff00ff, gainsboro: 0xffdcdcdc,
  ghostwhite: 0xfff8f8ff, gold: 0xffffd700, goldenrod: 0xffdaa520, gray: 0xff808080,
  green: 0xff008000, greenyellow: 0xffadff2f, grey: 0xff808080, honeydew: 0xfff0fff0,
  hotpink: 0xffff69b4, indianred: 0xffcd5c5c, indigo: 0xff4b0082, ivory: 0xfffffff0,
  khaki: 0xfff0e68c, lavender: 0xffe6e6fa, lavenderblush: 0xfffff0f5,
  lawngreen: 0xff7cfc00, lemonchiffon: 0xfffffacd, lightblue: 0xffadd8e6,
  lightcoral: 0xfff08080, lightcyan: 0xffe0ffff, lightgoldenrodyellow: 0xfffafad2,
  lightgray: 0xffd3d3d3, lightgreen: 0xff90ee90, lightgrey: 0xffd3d3d3,
  lightpink: 0xffffb6c1, lightsalmon: 0xffffa07a, lightseagreen: 0xff20b2aa,
  lightskyblue: 0xff87cefa, lightslategray: 0xff778899, lightslategrey: 0xff778899,
  lightsteelblue: 0xffb0c4de, lightyellow: 0xffffffe0, lime: 0xff00ff00,
  limegreen: 0xff32cd32, linen: 0xfffaf0e6, magenta: 0xffff00ff, maroon: 0xff800000,
  mediumaquamarine: 0xff66cdaa, mediumblue: 0xff0000cd, mediumorchid: 0xffba55d3,
  mediumpurple: 0xff9370db, mediumseagreen: 0xff3cb371, mediumslateblue: 0xff7b68ee,
  mediumspringgreen: 0xff00fa9a, mediumturquoise: 0xff48d1cc,
  mediumvioletred: 0xffc71585, midnightblue: 0xff191970, mintcream: 0xfff5fffa,
  mistyrose: 0xffffe4e1, moccasin: 0xffffe4b5, navajowhite: 0xffffdead, navy: 0xff000080,
  oldlace: 0xfffdf5e6, olive: 0xff808000, olivedrab: 0xff6b8e23, orange: 0xffffa500,
  orangered: 0xffff4500, orchid: 0xffda70d6, palegoldenrod: 0xffeee8aa,
  palegreen: 0xff98fb98, paleturquoise: 0xffafeeee, palevioletred: 0xffdb7093,
  papayawhip: 0xffffefd5, peachpuff: 0xffffdab9, peru: 0xffcd853f, pink: 0xffffc0cb,
  plum: 0xffdda0dd, powderblue: 0xffb0e0e6, purple: 0xff800080,
  rebeccapurple: 0xff663399, red: 0xffff0000, rosybrown: 0xffbc8f8f,
  royalblue: 0xff4169e1, saddlebrown: 0xff8b4513, salmon: 0xfffa8072,
  sandybrown: 0xfff4a460, seagreen: 0xff2e8b57, seashell: 0xfffff5ee, sienna: 0xffa0522d,
  silver: 0xffc0c0c0, skyblue: 0xff87ceeb, slateblue: 0xff6a5acd, slategray: 0xff708090,
  slategrey: 0xff708090, snow: 0xfffffafa, springgreen: 0xff00ff7f,
  steelblue: 0xff4682b4, tan: 0xffd2b48c, teal: 0xff008080, thistle: 0xffd8bfd8,
  tomato: 0xffff6347, turquoise: 0xff40e0d0, violet: 0xffee82ee, wheat: 0xfff5deb3,
  white: 0xffffffff, whitesmoke: 0xfff5f5f5, yellow: 0xffffff00,
  yellowgreen: 0xff9acd32,
};
