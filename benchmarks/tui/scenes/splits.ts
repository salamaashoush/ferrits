// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// A window tree over one document. What this pins is the arithmetic nobody can
// check by looking: which cells each pane got, where the separators are, and
// which window `ctrl-w l` finds from a given point.
//
// The last of those is the one that was wrong first. A neighbour found by
// walking the tree answers for panes that are siblings and not for panes that
// merely touch, and a cursor sitting on the row a separator occupies found
// nothing at all. It is geometry here, and the case below has the cursor on
// exactly that row.
import {
  Color, Dir, Rect, Splits, Style, Surface, Terminal, TextBuffer, View,
} from "ferrits:tui/widgets";

const t = new Terminal().open("off");
const out = process.stdout;

function shape(s: Splits): string {
  const parts: string[] = [];
  for (const id of s.windows) {
    const a = s.area(id);
    parts.push(`${id} ${a.x},${a.y} ${a.w}x${a.h}`);
  }
  return parts.join("  ");
}

const screen = new Rect(0, 0, 80, 22);
const splits = new Splits("one");
splits.layout(screen);
out.write(`whole:   ${shape(splits)}\n`);
splits.split("one", false, "two");
splits.layout(screen);
out.write(`vsplit:  ${shape(splits)}\n`);
splits.split("two", true, "three");
splits.layout(screen);
out.write(`split:   ${shape(splits)}\n`);
out.write(`gaps:    ${splits.separators.length}\n`);

// The pane to the right of `one`, from a row that lands on the separator
// between `two` and `three`. Walking sideways from there finds nothing; the
// nearest pane on that side is the answer.
const seam = splits.area("two").bottom;
out.write(`right of one at row ${seam}: ${splits.neighbour("one", Dir.right, 10, seam)}\n`);
out.write(`right of one at row 2:  ${splits.neighbour("one", Dir.right, 10, 2)}\n`);
out.write(`left of three:          ${splits.neighbour("three", Dir.left, 50, 18)}\n`);
out.write(`up from three:          ${splits.neighbour("three", Dir.up, 50, 18)}\n`);
out.write(`left of one:            "${splits.neighbour("one", Dir.left, 1, 1)}"\n`);
out.write(`order: ${splits.windows.join(" ")}  next(one)=${splits.next("one")}\n`);

splits.resize("one", false, 8);
splits.layout(screen);
out.write(`wider:   ${shape(splits)}\n`);
splits.balance();
splits.layout(screen);
out.write(`even:    ${shape(splits)}\n`);
splits.close("two");
splits.layout(screen);
out.write(`closed:  ${shape(splits)}  count=${splits.count}\n`);
splits.split("three", true, "two");
splits.layout(screen);

// One document under all of them, each window remembering its own place in it.
// The buffer holds the cursor edits happen at and a view holds a remembered
// one, so an edit through one window leaves the other looking where it was.
const doc: string[] = [];
for (let i = 0; i < 400; i++) doc.push(`${`${i + 1}`.padStart(3, " ")}  line ${i + 1} of the shared document`);
const buffer = new TextBuffer(doc.join("\n"));
const views = new Map<string, View>();
for (const id of splits.windows) views.set(id, new View(buffer));
views.get("one")!.row = 4;
views.get("two")!.row = 120;
views.get("two")!.col = 7;
views.get("three")!.row = 300;
views.get("three")!.scrollY = 296;

// An edit through `two` only, which the other two must not follow.
const two = views.get("two")!;
two.focus();
buffer.insert("EDITED ");
two.sync();
out.write(`after an edit in two: one at ${views.get("one")!.row}, two at ${two.row},${two.col}, three at ${views.get("three")!.row}\n`);
out.write(`line 121: ${JSON.stringify(buffer.line(120))}\n`);

const focused = "two";
t.draw((s: Surface) => {
  splits.layout(new Rect(0, 0, s.area.w, s.area.h - 1));
  for (const gap of splits.separators) {
    const view = s.sub(gap);
    view.fill(gap.w === 1 ? "│" : "─", Style.fore(Color.darkGrey));
  }
  for (const id of splits.windows) {
    const area = splits.area(id);
    const v = views.get(id)!;
    const body = new Rect(area.x, area.y, area.w, area.h - 1);
    v.reveal(body);
    const pane = s.sub(body);
    const lines = v.lines(body);
    for (let y = 0; y < lines.length; y++) {
      // One call a line rather than one a cluster: the budget is the pane's
      // and what comes back is what went in, so nothing measures the string a
      // second time.
      pane.textIn(0, y, body.w, lines[y]!, Style.none());
    }
    const bar = s.sub(new Rect(area.x, area.bottom - 1, area.w, 1));
    const on = id === focused;
    bar.fill(" ", on ? Style.fore(Color.black).on(Color.cyan) : Style.fore(Color.grey).on(Color.darkGrey));
    bar.textIn(1, 0, area.w - 2, `${id}  ${v.row + 1},${v.col + 1}`, on ? Style.fore(Color.black).on(Color.cyan).bold() : Style.fore(Color.grey).on(Color.darkGrey));
  }
  s.sub(new Rect(0, s.area.h - 1, s.area.w, 1)).text(
    0, 0, ` ${splits.count} windows, one buffer of ${buffer.rows} lines`, Style.fore(Color.grey),
  );
  const at = views.get(focused)!.cursorAt(
    new Rect(splits.area(focused).x, splits.area(focused).y, splits.area(focused).w, splits.area(focused).h - 1),
  );
  if (at[0]! >= 0) t.cursor(at[0]!, at[1]!);
});
t.close();
