// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// The whole editor, driven by the keys in `editor.keys` and drawn on every
// one of them. What it records is a session: the modes, the motions, the
// operators, a split, the file tree, the command line and the status lines,
// frame by frame, which is the only way the *diff* gets a gate -- a renderer
// that draws the right thing while repainting the screen on every keystroke is
// exactly the failure this layer exists to avoid.
//
// The pointer is in it too: the keys file ends with a drag on the separator a
// `ctrl-w v` made and a right click that opens the context menu, so the two
// things a mouse can do to a window layout are pinned rather than described.
//
// No pseudoterminal. `:term` is the one thing here that cannot be recorded:
// what a shell writes is that machine's hostname, that prompt and whatever the
// timing was. `scenes/vt.ts` gates the parser over bytes written down instead.
import { Surface, Terminal } from "ferrits:tui/widgets";
import { Doc, Editor } from "ferrits:tui/editor";

const FILES = new Map<string, string>();
FILES.set(
  "main.ts",
  [
    "// the entry point",
    "import { Rope } from \"ferrits:tui/widgets\";",
    "",
    "export function main(argv: string[]): number {",
    "  const doc = new Rope(argv[1] ?? \"\");",
    "  let total = 0;",
    "  for (let i = 0; i < doc.lines; i++) {",
    "    total += doc.line(i).length;",
    "  }",
    "  console.log(`${doc.lines} lines, ${total} characters`);",
    "  return 0;",
    "}",
  ].join("\n"),
);
FILES.set("notes.md", "# Notes\n\nA *paragraph* with `code` in it.\n\n- one\n- two\n");
FILES.set("data.json", "{\n  \"name\": \"probe\",\n  \"count\": 3,\n  \"ok\": true\n}\n");

const DIRS = new Map<string, string[]>();
DIRS.set(".", ["src", "main.ts", "notes.md", "data.json"]);
DIRS.set("./src", ["parse.ts", "emit.ts"]);

const editor = new Editor([new Doc("main.ts", FILES.get("main.ts")!)]);
editor.read = (path: string): string | undefined => FILES.get(path);
editor.write = (path: string, text: string): boolean => {
  FILES.set(path, text);
  return true;
};
editor.explorer.list = (path: string): string[] => DIRS.get(path === "" ? "." : path) ?? [];
editor.explorer.isDir = (path: string): boolean => DIRS.has(path);

const t = new Terminal().open("hover");
const out = process.stdout;

// Every event the harness types, then stop. A count rather than a sentinel,
// because a sentinel is one more thing to decode correctly.
let seen = 0;
t.draw((s: Surface) => editor.render(s));
while (seen < 100 && editor.running) {
  const e = t.waitFor(700);
  if (e === undefined) break;
  seen++;
  if (e.isMouse) editor.mouse(e);
  else if (!e.isResize) editor.key(e);
  t.draw((s: Surface) => editor.render(s));
}

out.write(`\nevents=${seen} windows=${editor.splits.count} docs=${editor.docs.length}\n`);
out.write(`current=${editor.doc.name} rows=${editor.doc.buffer.rows} modified=${editor.doc.modified}\n`);
out.write(`cursor=${editor.view.row + 1},${editor.view.col + 1} mode=${editor.vim.mode}\n`);
out.write(`register=${JSON.stringify(editor.vim.registers.get(""))}\n`);
out.write(`message=${JSON.stringify(editor.message)}\n`);
out.write(`context open=${editor.context.open} on=${editor.context.chosen?.label ?? "(none)"}\n`);
out.write(`separators=${editor.splits.separators.length} widths=${editor.splits.windows.map((w) => editor.splits.area(w).w).join(",")}\n`);
out.write(`the current document is now:\n${editor.doc.buffer.value}\n`);
t.close();
