// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// The form controls, driven by the keys in `controls.keys` and then drawn, so
// that both halves are pinned: what a keystroke does to the state, and what
// the state looks like on the screen.
//
// The text is deliberately full of things a cursor can get wrong. `é` written
// as two codepoints, a family emoji, a skin tone and a CJK pair are one
// grapheme each and two columns each where they are wide, so a backspace that
// counted codepoints would leave a bare accent and a selection that counted
// characters would cut a person out of the family.
import {
  Block, BorderSet, Checkbox, Clear, Color, Constraint, Dialog, Input, Layout,
  Menu, MenuItem, RadioGroup, Rect, Select, Style, Surface, Terminal, TextArea,
} from "ferrits:tui/widgets";

const t = new Terminal().open("hover");
const out = process.stdout;

const name = new Input("héllo 👨‍👩‍👧 中文");
const secret = new Input("hunter2");
secret.mask = "*";
const notes = new TextArea("first line\nsecond 👍🏽 line\nthird");
const wrap = new Checkbox("wrap", false);
const level = new RadioGroup(["debug", "info", "warn"], 0);
const theme = new Select(["nord", "gruvbox", "everforest"], 0);
const menu = new Menu([
  MenuItem.withHint("Copy", "ctrl-c"),
  MenuItem.separator(),
  MenuItem.disabled("Undo"),
  MenuItem.of("Select all"),
]);

// Every event the harness types, handed round in a fixed order. Which control
// gets it is this file's rule and not the framework's: nothing here reads an
// event by itself.
let seen = 0;
while (seen < 24) {
  const e = t.waitFor(600);
  if (e === undefined) break;
  seen++;
  if (seen <= 8) name.onKey(e);
  else if (seen <= 12) notes.onKey(e);
  else if (seen <= 14) wrap.onKey(e);
  else if (seen <= 16) level.onKey(e);
  else if (seen <= 19) theme.onKey(e);
  else menu.onKey(e);
}

out.write(`name=${JSON.stringify(name.value)} count=${name.count} width=${name.width}\n`);
out.write(`cursor=${name.cursor} anchor=${name.anchor} sel=${JSON.stringify(name.selection)}\n`);
out.write(`secret=${JSON.stringify(secret.value)} masked-draws-as=${secret.mask}\n`);
out.write(`notes=${JSON.stringify(notes.value)}\n`);
out.write(`notes at ${notes.row},${notes.column} rows=${notes.rows} sel=${JSON.stringify(notes.selection)}\n`);
out.write(`wrap=${wrap.checked} level=${level.selected} theme=${theme.value} open=${theme.isOpen}\n`);
out.write(`menu highlighted=${menu.chosen?.label ?? "(none)"} w=${menu.width} h=${menu.height}\n`);

// And the frame, so the drawing is pinned too. The dialog last of all, which
// is the whole of what layering is here: it dims what is under it rather than
// erasing it, blanks its own cells, and is drawn after everything else.
const dialog = new Dialog("Confirm", "the screen behind is dimmed,\nnot erased.", ["No", "Yes"]);
dialog.show();
dialog.move(1);
menu.openAt(2, 6);
t.draw((s: Surface) => {
  const rows = Layout.vertical([
    Constraint.length(3), Constraint.length(3), Constraint.length(1),
    Constraint.length(3), Constraint.fill(1),
  ]).split(s.area);
  const box = (area: Rect, title: string): Rect => {
    const b = Block.bordered().withSet(BorderSet.rounded()).withTitle(title)
      .withBorderStyle(Style.fore(Color.darkGrey));
    b.render(s.sub(area));
    return b.inner(area);
  };
  name.render(s.sub(box(rows[0]!, " name ")));
  secret.render(s.sub(box(rows[1]!, " password ")));
  wrap.render(s.sub(rows[2]!));
  theme.render(s.sub(box(rows[3]!, " theme ")), true);
  const notesArea = box(rows[4]!, " notes ");
  notes.render(s.sub(notesArea));
  level.render(s.sub(new Rect(notesArea.x + 40, notesArea.y, 20, 3)));
  menu.render(s);
  dialog.render(s);
});
t.close();
