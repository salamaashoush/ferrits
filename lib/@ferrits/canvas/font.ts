// The CSS `font` shorthand, as the 2D context's `font` reads it.
//
// `[ <style> || <variant> || <weight> || <stretch> ]? <size> [ / <line-height> ]?
// <family>#`, or one of the six system font keywords. The line height is
// read and dropped, which the standard says a canvas does with it.

export interface Font {
  /// 0 upright, 1 italic, 2 oblique, which is `SkFontStyle`'s order.
  slant: number;
  smallCaps: boolean;
  /// CSS's one to a thousand.
  weight: number;
  /// A `CanvasFontStretch` keyword, `normal` where the shorthand gave none.
  stretch: string;
  /// In pixels.
  size: number;
  /// The families in the order they were written, one a line, which is
  /// the shape the shim walks.
  families: string;
  /// What `font` answers when it is read back: the size in pixels, the
  /// normal values left out and the line height gone.
  text: string;
}

const STRETCHES = [
  "ultra-condensed", "extra-condensed", "condensed", "semi-condensed", "normal",
  "semi-expanded", "expanded", "extra-expanded", "ultra-expanded",
];

const SYSTEM = ["caption", "icon", "menu", "message-box", "small-caption", "status-bar"];

/// The absolute size keywords, in pixels at the default medium of sixteen.
const KEYWORD_SIZES: Record<string, number> = {
  "xx-small": 9, "x-small": 10, small: 13, medium: 16, large: 18, "x-large": 24,
  "xx-large": 32, "xxx-large": 48,
};

/// A length in pixels, relative ones against `base`, or NaN where the word
/// is not a length the shorthand allows as a size.
function size(word: string, base: number): number {
  const keyword = KEYWORD_SIZES[word];
  if (keyword !== undefined) return keyword;
  if (word === "larger") return base * 1.2;
  if (word === "smaller") return base / 1.2;
  let end = 0;
  while (end < word.length) {
    const c = word.charCodeAt(end);
    if (!((c >= 48 && c <= 57) || c === 46 || c === 43 || c === 45)) break;
    end++;
  }
  if (end === 0) return Number.NaN;
  const n = Number(word.slice(0, end));
  if (!Number.isFinite(n) || n < 0) return Number.NaN;
  switch (word.slice(end)) {
    case "px": return n;
    case "pt": return n * 4 / 3;
    case "pc": return n * 16;
    case "in": return n * 96;
    case "cm": return n * 96 / 2.54;
    case "mm": return n * 96 / 25.4;
    case "q": return n * 96 / 101.6;
    case "em": case "rem": return n * base;
    case "ex": return n * base / 2;
    case "ch": return n * base / 2;
    case "%": return n * base / 100;
    // A bare number is not a size, except nought, which is a length in
    // every unit at once.
    case "": return n === 0 ? 0 : Number.NaN;
    default: return Number.NaN;
  }
}

/// The families, unquoted, in order, or null for a list with an empty or an
/// unterminated name in it.
function families(text: string): string[] | null {
  const out: string[] = [];
  let at = 0;
  for (;;) {
    while (at < text.length && text.charCodeAt(at) === 32) at++;
    if (at >= text.length) return null;
    const quote = text.charAt(at);
    let name: string;
    if (quote === "\"" || quote === "'") {
      const close = text.indexOf(quote, at + 1);
      if (close < 0) return null;
      name = text.slice(at + 1, close);
      at = close + 1;
      while (at < text.length && text.charCodeAt(at) === 32) at++;
    } else {
      let comma = text.indexOf(",", at);
      if (comma < 0) comma = text.length;
      // An unquoted family is identifiers separated by spaces, which
      // collapse to one.
      name = text.slice(at, comma).trim().split(" ").filter(w => w !== "").join(" ");
      if (name === "") return null;
      at = comma;
    }
    out.push(name);
    if (at >= text.length) return out;
    if (text.charAt(at) !== ",") return null;
    at++;
  }
}

/// A family as it is read back: quoted where it is more than one
/// identifier, which is how Chromium serialises `font`.
function familyText(name: string): string {
  for (let i = 0; i < name.length; i++) {
    const c = name.charCodeAt(i);
    const plain = (c >= 97 && c <= 122) || (c >= 65 && c <= 90) || (c >= 48 && c <= 57)
      || c === 45 || c === 95 || c > 127;
    if (!plain) return "\"" + name + "\"";
  }
  return name;
}

/// The shorthand read, or null for one the grammar does not allow, which the
/// standard says leaves `font` as it was. `base` is the size `em` and the
/// percentages are relative to.
export function parseFont(value: string, base: number): Font | null {
  const text = value.trim();
  if (text === "") return null;
  const lower = text.toLowerCase();
  if (SYSTEM.includes(lower)) {
    return { slant: 0, smallCaps: false, weight: 400, stretch: "normal", size: 13,
      families: "system-ui\nsans-serif", text: "13px system-ui" };
  }
  let slant = 0;
  let smallCaps = false;
  let weight = 400;
  let stretch = "normal";
  let at = 0;
  // Up to four keywords before the size, in any order, each at most once.
  for (let taken = 0; taken <= 4; taken++) {
    while (at < lower.length && lower.charCodeAt(at) === 32) at++;
    let end = at;
    while (end < lower.length && lower.charCodeAt(end) !== 32) end++;
    const word = lower.slice(at, end);
    if (word === "normal") { at = end; continue; }
    if (word === "italic") { slant = 1; at = end; continue; }
    if (word === "oblique") {
      slant = 2;
      at = end;
      // An oblique may carry its angle, which the face match has no use for.
      let next = at;
      while (next < lower.length && lower.charCodeAt(next) === 32) next++;
      let after = next;
      while (after < lower.length && lower.charCodeAt(after) !== 32) after++;
      if (lower.slice(next, after).endsWith("deg")) at = after;
      continue;
    }
    if (word === "small-caps") { smallCaps = true; at = end; continue; }
    if (word === "bold") { weight = 700; at = end; continue; }
    if (word === "bolder") { weight = 700; at = end; continue; }
    if (word === "lighter") { weight = 100; at = end; continue; }
    if (STRETCHES.includes(word)) { stretch = word; at = end; continue; }
    const n = Number(word);
    if (word !== "" && Number.isFinite(n) && n >= 1 && n <= 1000 && !word.includes("/")) {
      // A number here is a weight; the size always carries a unit or is a
      // keyword, so the two cannot be confused.
      weight = n;
      at = end;
      continue;
    }
    break;
  }
  while (at < lower.length && lower.charCodeAt(at) === 32) at++;
  let end = at;
  while (end < lower.length && lower.charCodeAt(end) !== 32 && lower.charCodeAt(end) !== 47) end++;
  const px = size(lower.slice(at, end), base);
  if (Number.isNaN(px)) return null;
  at = end;
  while (at < lower.length && lower.charCodeAt(at) === 32) at++;
  if (at < lower.length && lower.charCodeAt(at) === 47) {
    // The line height, read past: `normal`, a number, a length or a
    // percentage, and nothing a canvas uses.
    at++;
    while (at < lower.length && lower.charCodeAt(at) === 32) at++;
    while (at < lower.length && lower.charCodeAt(at) !== 32) at++;
  }
  const list = families(text.slice(at));
  if (list === null) return null;
  let serialised = "";
  if (slant === 1) serialised += "italic ";
  if (slant === 2) serialised += "oblique ";
  if (smallCaps) serialised += "small-caps ";
  if (weight === 700) serialised += "bold ";
  else if (weight !== 400) serialised += weight + " ";
  if (stretch !== "normal") serialised += stretch + " ";
  serialised += px + "px " + list.map(familyText).join(", ");
  return { slant, smallCaps, weight, stretch, size: px, families: list.join("\n"),
    text: serialised };
}
