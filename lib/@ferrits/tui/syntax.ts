// Colouring a line of code, from a table of patterns per language.
//
// **Not tree-sitter.** That is a C library with a build system, and putting one
// back on a link line this project spent work clearing needs a measurement
// saying it is worth it. What an editor's viewport actually asks for is the
// tokens of forty lines, which is a scan of about three thousand characters,
// and the answer below is one pass with no backtracking.
//
// **Not `RegExp` either, and that one is a gap rather than a choice.** A
// pattern written down here compiles to an LLVM matcher, which is the fastest
// thing this project has and exactly what a tokeniser wants; what it wants is
// the *sticky* form, `/.../y` with `lastIndex`, so each pattern is tried at one
// position and the winner advances the cursor. `y` is refused at construction
// and a written-down pattern has no `lastIndex` to carry, so the loop cannot be
// written. `NEXT-TUI.md` says what it would take.
//
// A token is three numbers in three arrays and not an object, because a frame
// makes thousands of them and an object each would be an allocation each. The
// offsets are into the line's own string, so a run is a `slice` and the widths
// come from the walk that draws.
import { graphemes, widthOf } from "ferrits:tui";
import { Color, Style, rgb } from "./style.ts";
import { Surface } from "./surface.ts";

/// What a run of characters is.
export const Tok = {
  text: 0,
  keyword: 1,
  type: 2,
  string: 3,
  number: 4,
  comment: 5,
  punct: 6,
  constant: 7,
  call: 8,
  property: 9,
  escape: 10,
  heading: 11,
  emphasis: 12,
  link: 13,
};

/// The end state a line leaves behind, which is the whole of what a
/// line-oriented scanner needs from the line before it.
///
/// Zero is "nothing open". A block comment is its nesting depth, which only
/// Rust uses and which is why it is a count rather than a flag. A string that
/// may span lines is the delimiter it is waiting for, held as an index into
/// the language's own list so the number stays small and printable.
const S_NORMAL = 0;
const S_STRING = 64;
const S_FENCE = 128;

/// What a language is, as a table.
export class Language {
  readonly name: string;
  readonly keywords: Set<string>;
  readonly types: Set<string>;
  readonly constants: Set<string>;
  readonly lineComment: string;
  readonly blockOpen: string;
  readonly blockClose: string;
  /// Nesting, which Rust's block comments do and C's do not.
  readonly nestedBlocks: boolean;
  /// The string delimiters, one character each.
  readonly quotes: string;
  /// Which of them may run past the end of a line.
  readonly spans: string;
  /// True where this is prose rather than code, which is a different scan and
  /// not a different table.
  readonly prose: boolean;

  constructor(
    name: string,
    keywords: string,
    types: string,
    constants: string,
    lineComment: string,
    blockOpen: string,
    blockClose: string,
    nestedBlocks: boolean,
    quotes: string,
    spans: string,
    prose: boolean,
  ) {
    this.name = name;
    this.keywords = words(keywords);
    this.types = words(types);
    this.constants = words(constants);
    this.lineComment = lineComment;
    this.blockOpen = blockOpen;
    this.blockClose = blockClose;
    this.nestedBlocks = nestedBlocks;
    this.quotes = quotes;
    this.spans = spans;
    this.prose = prose;
  }
}

function words(s: string): Set<string> {
  const out = new Set<string>();
  if (s === "") return out;
  for (const w of s.split(" ")) out.add(w);
  return out;
}

// ------------------------------------------------------------- the table

export const TypeScript = new Language(
  "typescript",
  "abstract as async await break case catch class const continue debugger declare default delete do else enum export extends finally for from function get if implements import in infer instanceof interface is keyof let namespace new of package private protected public readonly return satisfies set static super switch this throw try type typeof var void while with yield",
  "any bigint boolean never null number object string symbol undefined unknown Array Map Set Promise Record Partial Readonly Uint8Array Int32Array Float64Array",
  "true false null undefined NaN Infinity",
  "//",
  "/*",
  "*/",
  false,
  "\"'`",
  "`",
  false,
);

export const Rust = new Language(
  "rust",
  "as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait type unsafe use where while",
  "bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize String Vec Option Result Box Rc Arc HashMap HashSet",
  "true false None Some Ok Err",
  "//",
  "/*",
  "*/",
  true,
  "\"'",
  "",
  false,
);

export const C = new Language(
  "c",
  "auto break case const continue default do else enum extern for goto if inline register restrict return signed sizeof static struct switch typedef union unsigned volatile while _Atomic _Bool _Static_assert",
  "char double float int long size_t ssize_t uint8_t uint16_t uint32_t uint64_t int8_t int16_t int32_t int64_t void bool FILE",
  "NULL true false",
  "//",
  "/*",
  "*/",
  false,
  "\"'",
  "",
  false,
);

export const Json = new Language(
  "json",
  "",
  "",
  "true false null",
  "",
  "",
  "",
  false,
  "\"",
  "",
  false,
);

export const Markdown = new Language(
  "markdown", "", "", "", "", "", "", false, "", "", true,
);

/// The language a file name says it is, or `undefined`.
export function languageOf(path: string): Language | undefined {
  const dot = path.lastIndexOf(".");
  const ext = dot < 0 ? "" : path.slice(dot + 1);
  if (ext === "ts" || ext === "tsx" || ext === "js" || ext === "mjs" || ext === "jsx") {
    return TypeScript;
  }
  if (ext === "rs") return Rust;
  if (ext === "c" || ext === "h" || ext === "cc" || ext === "cpp" || ext === "hpp") return C;
  if (ext === "json") return Json;
  if (ext === "md" || ext === "markdown") return Markdown;
  return undefined;
}

// ------------------------------------------------------------- the runs

/// The runs of one line, as three arrays rather than a list of objects.
///
/// Refilled rather than rebuilt: `reset` moves a count and the arrays keep
/// their slots, so a viewport redrawn sixty times a second allocates nothing
/// after the first frame.
export class Tokens {
  starts: number[];
  ends: number[];
  kinds: number[];
  count: number;
  /// What the line left open, which is the next line's starting state.
  state: number;

  constructor() {
    this.starts = [];
    this.ends = [];
    this.kinds = [];
    this.count = 0;
    this.state = S_NORMAL;
  }

  reset(): void {
    this.count = 0;
  }

  add(from: number, to: number, kind: number): void {
    if (to <= from) return;
    const at = this.count;
    if (at < this.starts.length) {
      this.starts[at] = from;
      this.ends[at] = to;
      this.kinds[at] = kind;
    } else {
      this.starts.push(from);
      this.ends.push(to);
      this.kinds.push(kind);
    }
    this.count = at + 1;
  }
}

function isDigit(c: number): boolean {
  return c >= 48 && c <= 57;
}

function isWordStart(c: number): boolean {
  // Anything above ASCII is a word character, which keeps a surrogate pair
  // inside one run: a token boundary is only ever taken at an ASCII byte, so
  // no run can be cut through a character.
  return (c >= 97 && c <= 122) || (c >= 65 && c <= 90) || c === 95 || c === 36 || c >= 128;
}

function isWord(c: number): boolean {
  return isWordStart(c) || isDigit(c);
}

function isUpper(c: number): boolean {
  return c >= 65 && c <= 90;
}

/// One line's runs, given what the line before it left open.
export function scan(lang: Language, line: string, state: number, out: Tokens): void {
  out.reset();
  if (lang.prose) {
    scanProse(line, state, out);
    return;
  }
  const n = line.length;
  let i = 0;
  let open = state;

  // Whatever the line before left unfinished, finished first.
  if (open >= S_STRING) {
    const quote = lang.spans[open - S_STRING] ?? "";
    const end = closeString(line, 0, quote);
    out.add(0, end, Tok.string);
    if (end >= n) {
      out.state = open;
      return;
    }
    i = end;
    open = S_NORMAL;
  } else if (open > S_NORMAL) {
    const at = closeBlock(lang, line, 0, open);
    out.add(0, at >= 0 ? at : n, Tok.comment);
    if (at < 0) {
      out.state = depthAfter(lang, line, 0, open);
      return;
    }
    i = at;
    open = S_NORMAL;
  }

  while (i < n) {
    const c = line.charCodeAt(i);

    if (lang.lineComment !== "" && starts(line, i, lang.lineComment)) {
      out.add(i, n, Tok.comment);
      i = n;
      break;
    }
    if (lang.blockOpen !== "" && starts(line, i, lang.blockOpen)) {
      const from = i;
      const at = closeBlock(lang, line, i + lang.blockOpen.length, 1);
      if (at < 0) {
        out.add(from, n, Tok.comment);
        out.state = depthAfter(lang, line, i + lang.blockOpen.length, 1);
        return;
      }
      out.add(from, at, Tok.comment);
      i = at;
      continue;
    }
    const quote = lang.quotes.indexOf(line[i]!);
    if (quote >= 0) {
      const q = lang.quotes[quote]!;
      const end = closeString(line, i + 1, q);
      out.add(i, end, Tok.string);
      if (end >= n && line.charCodeAt(n - 1) !== q.charCodeAt(0)) {
        const spans = lang.spans.indexOf(q);
        if (spans >= 0) {
          out.state = S_STRING + spans;
          return;
        }
      }
      i = end;
      continue;
    }
    if (isDigit(c) || (c === 46 && isDigit(line.charCodeAt(i + 1)))) {
      let j = i;
      while (j < n && (isWord(line.charCodeAt(j)) || line.charCodeAt(j) === 46)) j++;
      out.add(i, j, Tok.number);
      i = j;
      continue;
    }
    if (isWordStart(c)) {
      let j = i;
      while (j < n && isWord(line.charCodeAt(j))) j++;
      const word = line.slice(i, j);
      let kind = Tok.text;
      if (lang.keywords.has(word)) kind = Tok.keyword;
      else if (lang.constants.has(word)) kind = Tok.constant;
      else if (lang.types.has(word) || isUpper(c)) kind = Tok.type;
      else if (i > 0 && line.charCodeAt(i - 1) === 46) kind = Tok.property;
      else if (line.charCodeAt(j) === 40) kind = Tok.call;
      // A call wins over a property, because `a.b()` reads as the call.
      if (kind === Tok.property && line.charCodeAt(j) === 40) kind = Tok.call;
      out.add(i, j, kind);
      i = j;
      continue;
    }
    if (c === 32 || c === 9) {
      let j = i;
      while (j < n && (line.charCodeAt(j) === 32 || line.charCodeAt(j) === 9)) j++;
      i = j;
      continue;
    }
    // A run of punctuation is one token, and it stops at anything that opens
    // something else: a quote and a comment marker are punctuation by their
    // character codes, so without this `x="a"` swallows the quote and the rest
    // of the line is scanned as if it were outside the string.
    let j = i;
    while (j < n && isPunct(line.charCodeAt(j))) {
      if (lang.quotes.indexOf(line[j]!) >= 0) break;
      if (j > i && (starts(line, j, lang.lineComment) || starts(line, j, lang.blockOpen))) break;
      j++;
    }
    if (j === i) j = i + 1;
    out.add(i, j, Tok.punct);
    i = j;
  }
  out.state = S_NORMAL;
}

function isPunct(c: number): boolean {
  return (
    (c >= 33 && c <= 47) || (c >= 58 && c <= 64) || (c >= 91 && c <= 96) || (c >= 123 && c <= 126)
  );
}

function starts(line: string, at: number, what: string): boolean {
  if (what === "") return false;
  for (let k = 0; k < what.length; k++) {
    if (line.charCodeAt(at + k) !== what.charCodeAt(k)) return false;
  }
  return true;
}

/// Just past the closing quote, or the line's end.
function closeString(line: string, from: number, quote: string): number {
  const q = quote.charCodeAt(0);
  const n = line.length;
  let i = from;
  while (i < n) {
    const c = line.charCodeAt(i);
    if (c === 92) {
      i += 2;
      continue;
    }
    if (c === q) return i + 1;
    i++;
  }
  return n;
}

/// Just past the end of a block comment open to `depth`, or -1 where the line
/// does not close it.
function closeBlock(lang: Language, line: string, from: number, depth: number): number {
  const n = line.length;
  let at = depth;
  let i = from;
  while (i < n) {
    if (lang.nestedBlocks && starts(line, i, lang.blockOpen)) {
      at++;
      i += lang.blockOpen.length;
      continue;
    }
    if (starts(line, i, lang.blockClose)) {
      at--;
      i += lang.blockClose.length;
      if (at <= 0) return i;
      continue;
    }
    i++;
  }
  return -1;
}

/// The depth a line leaves a block comment at, where it did not close it.
function depthAfter(lang: Language, line: string, from: number, depth: number): number {
  if (!lang.nestedBlocks) return depth;
  const n = line.length;
  let at = depth;
  let i = from;
  while (i < n) {
    if (starts(line, i, lang.blockOpen)) {
      at++;
      i += lang.blockOpen.length;
      continue;
    }
    if (starts(line, i, lang.blockClose)) {
      at--;
      i += lang.blockClose.length;
      continue;
    }
    i++;
  }
  return at < 1 ? 1 : at;
}

/// Markdown, which is prose with marks in it rather than code.
function scanProse(line: string, state: number, out: Tokens): void {
  const n = line.length;
  if (starts(line, 0, "```") || starts(line, 0, "~~~")) {
    out.add(0, n, Tok.keyword);
    out.state = state === S_FENCE ? S_NORMAL : S_FENCE;
    return;
  }
  if (state === S_FENCE) {
    out.add(0, n, Tok.string);
    out.state = S_FENCE;
    return;
  }
  out.state = S_NORMAL;
  if (n === 0) return;
  if (line.charCodeAt(0) === 35) {
    out.add(0, n, Tok.heading);
    return;
  }
  if (line.charCodeAt(0) === 62) {
    out.add(0, n, Tok.comment);
    return;
  }
  let i = 0;
  // A list bullet or a quote marker, which is punctuation and not the text.
  while (i < n && (line.charCodeAt(i) === 32 || line.charCodeAt(i) === 9)) i++;
  const c = line.charCodeAt(i);
  if ((c === 45 || c === 42 || c === 43) && line.charCodeAt(i + 1) === 32) {
    out.add(i, i + 1, Tok.punct);
    i += 2;
  }
  let run = i;
  while (i < n) {
    const ch = line.charCodeAt(i);
    if (ch === 96) {
      const end = line.indexOf("`", i + 1);
      const to = end < 0 ? n : end + 1;
      out.add(run, i, Tok.text);
      out.add(i, to, Tok.string);
      i = to;
      run = i;
      continue;
    }
    if (ch === 42 || ch === 95) {
      const two = line.charCodeAt(i + 1) === ch;
      const mark = two ? line.slice(i, i + 2) : line.slice(i, i + 1);
      const end = line.indexOf(mark, i + mark.length);
      if (end > 0) {
        out.add(run, i, Tok.text);
        out.add(i, end + mark.length, Tok.emphasis);
        i = end + mark.length;
        run = i;
        continue;
      }
    }
    if (ch === 91) {
      const end = line.indexOf("]", i + 1);
      if (end > 0) {
        const close = line.charCodeAt(end + 1) === 40 ? line.indexOf(")", end) : -1;
        const to = close > 0 ? close + 1 : end + 1;
        out.add(run, i, Tok.text);
        out.add(i, to, Tok.link);
        i = to;
        run = i;
        continue;
      }
    }
    i++;
  }
  out.add(run, n, Tok.text);
}

// ----------------------------------------------------------- the states

/// A document's line states, kept so that a viewport in the middle of a file
/// does not have to be reached by scanning from the top of it every frame.
///
/// The states below a change are what a change invalidates, and nothing above
/// it: typing inside a string only moves the frontier down from that line.
/// The scan to reach a viewport is paid once, and after that a keystroke costs
/// the lines between the edit and the bottom of the screen.
export class States {
  #ends: number[];
  /// States are right for lines `[0, known)`.
  #known: number;
  #version: number;
  #lang: Language;
  #scratch: Tokens;

  constructor(lang: Language) {
    this.#ends = [];
    this.#known = 0;
    this.#version = -1;
    this.#lang = lang;
    this.#scratch = new Tokens();
  }

  get language(): Language {
    return this.#lang;
  }

  set language(next: Language) {
    this.#lang = next;
    this.#known = 0;
  }

  /// Everything from this line on is unknown again.
  invalidate(row: number): void {
    if (row < this.#known) this.#known = Math.max(0, row);
  }

  /// The state a line begins in, scanning whatever has not been scanned.
  ///
  /// `lines` is asked for the rows it needs in one call rather than one at a
  /// time, which on a rope is one walk instead of one descent a line.
  at(row: number, version: number, lines: (from: number, to: number) => string[]): number {
    // The version is remembered and **not** acted on. Throwing the frontier
    // away whenever the document changed meant a keystroke at line 2,500
    // rescanned 2,500 lines to find the state at the top of the window, once
    // per frame: the edit is where the states stop being right, and
    // `invalidate` is what says where that was.
    this.#version = version;
    if (row <= 0) return S_NORMAL;
    if (row <= this.#known) return this.#ends[row - 1] ?? S_NORMAL;
    const from = this.#known;
    const rows = lines(from, row);
    let state = from === 0 ? S_NORMAL : (this.#ends[from - 1] ?? S_NORMAL);
    for (let i = 0; i < rows.length; i++) {
      scan(this.#lang, rows[i]!, state, this.#scratch);
      state = this.#scratch.state;
      const at = from + i;
      if (at < this.#ends.length) this.#ends[at] = state;
      else this.#ends.push(state);
    }
    this.#known = from + rows.length;
    return state;
  }
}

/// The runs of the rows on screen, kept until something changes them.
///
/// Tokenising forty lines is 25 us, which is more than a whole frame costs, so
/// doing it once a frame would double what the editor pays to draw a screen
/// nothing happened to. Keyed on the document's version and the first visible
/// row: scrolling and typing each pay for one screenful, and a still frame
/// pays nothing.
///
/// The `Tokens` are reused rather than rebuilt, so a screenful of runs is
/// allocated once for the life of the window and not once a frame.
export class Highlighter {
  #states: States;
  #rows: Tokens[];
  #text: string[];
  #from: number;
  #count: number;
  #version: number;

  constructor(lang: Language) {
    this.#states = new States(lang);
    this.#rows = [];
    this.#text = [];
    this.#from = -1;
    this.#count = 0;
    this.#version = -1;
  }

  get language(): Language {
    return this.#states.language;
  }

  set language(next: Language) {
    this.#states.language = next;
    this.#from = -1;
  }

  /// Everything from this row on has to be scanned again, which is what an
  /// edit at that row means and what nothing above it means.
  invalidate(row: number): void {
    this.#states.invalidate(row);
    this.#from = -1;
  }

  /// The rows `[from, from + count)`, scanned if they are not already.
  window(
    from: number,
    count: number,
    version: number,
    lines: (a: number, b: number) => string[],
  ): void {
    if (this.#from === from && this.#count === count && this.#version === version) return;
    const rows = lines(from, from + count);
    let state = this.#states.at(from, version, lines);
    for (let i = 0; i < rows.length; i++) {
      while (this.#rows.length <= i) this.#rows.push(new Tokens());
      while (this.#text.length <= i) this.#text.push("");
      const t = this.#rows[i]!;
      scan(this.#states.language, rows[i]!, state, t);
      this.#text[i] = rows[i]!;
      state = t.state;
    }
    this.#from = from;
    this.#count = rows.length;
    this.#version = version;
  }

  get rows(): number {
    return this.#count;
  }

  tokens(i: number): Tokens {
    return this.#rows[i]!;
  }

  text(i: number): string {
    return this.#text[i]!;
  }
}

// ------------------------------------------------------------- the paint

/// A style per token kind.
export class Theme {
  styles: Style[];

  constructor(styles: Style[]) {
    this.styles = styles;
  }

  of(kind: number): Style {
    return this.styles[kind] ?? this.styles[0]!;
  }
}

/// A style for each of the kinds above, in that order.
///
/// A default rather than a rule: a program that wants different colours builds
/// a `Theme` of its own, and nothing here reads this one unless it is handed
/// over. It is here because every editor needs one and picking fourteen
/// colours is not the interesting part of writing one.
export function defaultTheme(): Theme {
  return new Theme([
    Style.none(),
    Style.fore(rgb(0xc6, 0x78, 0xdd)),
    Style.fore(rgb(0xe5, 0xc0, 0x7b)),
    Style.fore(rgb(0x98, 0xc3, 0x79)),
    Style.fore(rgb(0xd1, 0x9a, 0x66)),
    Style.fore(Color.grey).italic(),
    Style.fore(rgb(0x56, 0xb6, 0xc2)),
    Style.fore(rgb(0xd1, 0x9a, 0x66)),
    Style.fore(rgb(0x61, 0xaf, 0xef)),
    Style.fore(rgb(0xe0, 0x6c, 0x75)),
    Style.fore(rgb(0x56, 0xb6, 0xc2)),
    Style.fore(rgb(0x61, 0xaf, 0xef)).bold(),
    Style.none().italic(),
    Style.fore(rgb(0x56, 0xb6, 0xc2)).underline(),
  ]);
}

/// One line's runs, drawn.
///
/// `skip` is how many columns have scrolled off the left. A run entirely
/// before it is not drawn at all and the one that straddles it is cut, which
/// is the only place this has to walk clusters: cutting a string at a column
/// is the walk that draws, and doing it in the layout instead puts every wide
/// glyph on the line off by one.
///
/// Answers the columns it used.
export function paint(
  s: Surface,
  y: number,
  line: string,
  tokens: Tokens,
  theme: Theme,
  skip: number,
  width: number,
): number {
  let col = 0;
  let x = 0;
  for (let i = 0; i < tokens.count && x < width; i++) {
    const from = tokens.starts[i]!;
    const to = tokens.ends[i]!;
    // The gap the scanner skipped, which is whitespace and needs no style.
    if (i > 0) {
      const prev = tokens.ends[i - 1]!;
      if (from > prev) {
        const gap = line.slice(prev, from);
        const w = widthOf(gap);
        if (col + w <= skip) {
          col += w;
        } else if (col >= skip) {
          x += s.textIn(x, y, width - x, gap, theme.of(Tok.text));
          col += w;
        } else {
          const cut = cutColumns(gap, skip - col);
          x += s.textIn(x, y, width - x, cut, theme.of(Tok.text));
          col = skip + widthOf(cut);
        }
      }
    } else if (from > 0) {
      const gap = line.slice(0, from);
      const w = widthOf(gap);
      if (col + w <= skip) {
        col += w;
      } else {
        const cut = col >= skip ? gap : cutColumns(gap, skip - col);
        x += s.textIn(x, y, width - x, cut, theme.of(Tok.text));
        col += w;
      }
    }
    const run = line.slice(from, to);
    const w = widthOf(run);
    if (col + w <= skip) {
      col += w;
      continue;
    }
    const style = theme.of(tokens.kinds[i]!);
    if (col >= skip) {
      x += s.textIn(x, y, width - x, run, style);
      col += w;
      continue;
    }
    const cut = cutColumns(run, skip - col);
    x += s.textIn(x, y, width - x, cut, style);
    col += w;
  }
  return x;
}

/// A string with a number of columns taken off the front, cut at a cluster.
function cutColumns(s: string, columns: number): string {
  if (columns <= 0) return s;
  const parts = graphemes(s);
  let at = 0;
  let i = 0;
  while (i < parts.length && at < columns) {
    at += widthOf(parts[i]!);
    i++;
  }
  return parts.slice(i).join("");
}
