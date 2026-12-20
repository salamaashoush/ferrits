// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// The tokeniser, and the runs it paints. What this pins is the classification
// -- which is a thing you can look at and still not check, because a keyword
// coloured as a name looks like a theme decision -- and the multi-line state
// machine, which nothing on a screen shows at all: a block comment left open
// on one line and closed on the next is two lines that each look right and a
// state number between them that has to be carried.
//
// Two of the cases below were wrong and neither showed. A run of punctuation
// swallowed the quote that followed it, so `x="a"` scanned the rest of the
// line as though it were outside the string; and a nested `/* /* */ */` in
// Rust closed at the first `*/`, which C is right to do and Rust is not.
import {
  Color, Constraint, Highlighter, Json, Layout, Markdown, Rect, Rust, Style,
  Surface, Terminal, Tokens, TypeScript, defaultTheme, languageOf, paint, scan,
} from "ferrits:tui/widgets";
import type { Language } from "ferrits:tui/widgets";

const t = new Terminal().open("off");
const out = process.stdout;
const KIND = ["text", "kw", "type", "str", "num", "com", "punct", "const", "call", "prop", "esc", "head", "em", "link"];

const scratch = new Tokens();
function dump(lang: Language, line: string, state: number): void {
  scan(lang, line, state, scratch);
  const parts: string[] = [];
  for (let i = 0; i < scratch.count; i++) {
    parts.push(`${KIND[scratch.kinds[i]!]}:${JSON.stringify(line.slice(scratch.starts[i]!, scratch.ends[i]!))}`);
  }
  out.write(`${parts.join(" ")}  ->${scratch.state}\n`);
}

dump(TypeScript, 'const x: Map<string, number> = new Map(); // note', 0);
dump(TypeScript, 'x="a";y=/*c*/1;', 0);
dump(TypeScript, 'foo.bar(1.5, "a\\"b");', 0);
dump(TypeScript, '/* left open', 0);
dump(TypeScript, 'and closed here */ const a = 1;', 1);
dump(TypeScript, 'const s = `line one', 0);
dump(TypeScript, 'line two`; let z = 2;', 64);
dump(TypeScript, 'const s = "héllo 👨‍👩‍👧 中文"; // wide', 0);
dump(Rust, 'pub fn main() { /* a /* nested */ one */ Ok(()) }', 0);
dump(Rust, '/* outer /* inner', 0);
dump(Rust, 'still inside */ still */ let v: Vec<u8> = vec![];', 2);
dump(Json, '{"a": [1, true, null], "b": "x"}', 0);
dump(Markdown, '# A heading', 0);
dump(Markdown, 'some *emph* and `code` and [a link](http://x)', 0);
dump(Markdown, '```ts', 0);
dump(Markdown, 'const inside = 1;', 128);
out.write(`by name: ${languageOf("a.ts")?.name} ${languageOf("a.rs")?.name} ${languageOf("a.c")?.name} ${languageOf("a.json")?.name} ${languageOf("a.md")?.name} ${languageOf("a.zzz") === undefined}\n`);

// And the paint, on a screen. Two panes, one of them scrolled sideways past a
// wide glyph, which is the one place the painter has to walk clusters: cutting
// a run at a column is the walk that draws, and measuring it here instead puts
// every wide glyph on the line off by one.
const CODE = [
  "// a header comment",
  "import { Rope } from \"ferrits:tui/widgets\";",
  "",
  "export class Editor {",
  "  #buffer: TextBuffer;",
  "  /* a block",
  "     over two lines */",
  "  constructor(text: string) {",
  "    this.#buffer = new TextBuffer(text);",
  "    const n = 1_000 + 2.5;",
  "    const s = `héllo 中文 ${n}`;",
  "  }",
  "}",
];
const WIDE = [
  "const label = \"中文中文中文 tail\";",
  "const plain = \"abcdefghijklmnop tail\";",
  "// 中文 comment 中文 tail",
];

const theme = defaultTheme();
const left = new Highlighter(TypeScript);
const right = new Highlighter(TypeScript);

t.draw((s: Surface) => {
  const cols = Layout.horizontal([Constraint.fill(1), Constraint.fill(1)]).spacing(1).split(s.area);
  s.sub(new Rect(cols[0]!.right, 0, 1, s.area.h)).fill("│", Style.fore(Color.darkGrey));

  left.window(0, CODE.length, 1, (a, b) => CODE.slice(a, b));
  const pane = s.sub(cols[0]!);
  for (let y = 0; y < left.rows; y++) {
    paint(pane, y, left.text(y), left.tokens(y), theme, 0, cols[0]!.w);
  }

  // The same lines with eight columns scrolled off the left, where the cut
  // lands inside a run of wide glyphs on the first of them.
  right.window(0, WIDE.length, 1, (a, b) => WIDE.slice(a, b));
  const other = s.sub(cols[1]!);
  for (let y = 0; y < right.rows; y++) {
    other.textIn(0, y * 2, cols[1]!.w, right.text(y), Style.fore(Color.darkGrey));
    paint(other, y * 2 + 1, right.text(y), right.tokens(y), theme, 8, cols[1]!.w);
  }
});
t.close();
