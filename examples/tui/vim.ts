// An editor: splits, a file tree, syntax highlighting, modal editing, a menu
// bar, a command line, and a shell in a pane.
//
//   ferrits run examples/tui/vim.ts [file...]
//
// Everything below the file handling is `ferrits:tui/editor`, which is where the
// modes, the panes, the tree and the terminal live. What is here is the part a
// library has no business doing: reading and writing files, listing a
// directory, and knowing what `$SHELL` is.
//
// Keys: the vim ones. `:w`, `:q`, `:sp`, `:vs`, `:e f`, `:term`, `:Ex`,
// `:set nu`, `:%s/a/b/g`, `/pattern`. `ctrl-w` then `hjkl s v c o = e t`.
// `alt-m` opens the menu bar.
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { Surface, Terminal } from "ferrits:tui/widgets";
import { Doc, Editor } from "ferrits:tui/editor";

const files = process.argv.slice(2);
const docs: Doc[] = [];
for (const name of files) {
  docs.push(new Doc(name, existsSync(name) ? readFileSync(name, "utf8") : ""));
}

const editor = new Editor(docs);
editor.read = (path: string): string | undefined => {
  if (!existsSync(path)) return undefined;
  return readFileSync(path, "utf8");
};
editor.write = (path: string, text: string): boolean => {
  writeFileSync(path, text);
  return true;
};
editor.shellCommand = process.env.SHELL ?? "/bin/sh";
editor.explorer.list = (path: string): string[] => {
  const at = path === "" ? "." : path;
  if (!existsSync(at)) return [];
  const names: string[] = [];
  for (const name of readdirSync(at)) {
    // Dotfiles are noise in a project tree until somebody asks for them.
    if (!name.startsWith(".")) names.push(name);
  }
  return names;
};
editor.explorer.isDir = (path: string): boolean => {
  if (!existsSync(path)) return false;
  return statSync(path).isDirectory();
};
// A Nerd Font where the terminal says it has one. There is no way to ask, so
// this is what the environment says and nothing more.
const term = process.env.TERM_PROGRAM ?? "";
if (process.env.FERRITS_NERD_FONT === "1" || term === "WezTerm" || term === "ghostty") {
  editor.explorer.useNerdFont(true);
}

const t = new Terminal().open("hover");
// The cursor's shape follows the mode, and only when it changes: sending
// `DECSCUSR` every frame is bytes a remote session pays for nothing.
let shape: "bar" | "block" | "underline" | "" = "";
// A terminal pane needs a real cursor and the editor asks for one where it
// wants it, so the frame ends by placing or hiding it rather than by leaving
// whatever the last widget did.
while (editor.running) {
  // The children first, so a frame draws what they wrote rather than showing
  // it one frame late.
  editor.poll();
  const want = editor.cursorShape;
  if (want !== shape) {
    t.cursorStyle(want);
    shape = want;
  }
  // Inside the frame, because `setCursor` is a note termbox acts on when it
  // presents: placed after the draw it is where the cursor *was*, so it
  // trailed a keystroke behind the letters and the `:` line looked dead.
  t.draw((s: Surface) => {
    editor.render(s);
    const at = editor.cursorAt();
    if (at[0]! >= 0) t.cursor(at[0]!, at[1]!);
    else t.noCursor();
  });

  // A deadline rather than a wait: a shell writes when it likes and a loop
  // that blocked on the keyboard would not draw until the next keystroke.
  const e = t.waitFor(editor.shells.size > 0 ? 16 : 250);
  if (e === undefined) continue;
  if (e.isResize) {
    // Nothing to do but draw: `width()` and `height()` are read rather than
    // stored, the layout is computed from the area every frame, and each shell
    // is told its pane's new size on the way past, which is what sends the
    // child its `SIGWINCH`.
    continue;
  }
  if (e.isMouse) {
    editor.mouse(e);
    continue;
  }
  editor.key(e);
}
t.close();
