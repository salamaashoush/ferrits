// not-in-conformance: `ferrits:tui` is this compiler's own surface and node has
// no such module. `golden.sh` is the gate for this file.
//
// The system monitor's frame, from the canned machine in
// `examples/tui/sample.ts` rather than from this one. That split is what makes
// a program whose whole point is live data checkable: `dashboard.ts` renders a
// snapshot and nothing else, so the same code draws both and a change to any
// widget shows up here as changed bytes.
//
// Four clicks are replayed against the areas the first frame left on the `Ui`,
// which is the whole of what mouse support amounts to above the C: a position,
// the arithmetic the widget drew with, and an index.
import { Event, Terminal } from "ferrits:tui/widgets";
import { click, columnCentre, draw, headerRow, key, Ui }
  from "../../../examples/tui/dashboard.ts";
import { sample } from "../../../examples/tui/sample.ts";

// A fixed frame time, so the tweens and the spinner move by exactly the same
// amount every run. Thirty frames a second is what the live program draws at.
const FRAME = 1 / 30;

const snap = sample();
const ui = new Ui();
const t = new Terminal().open("off");

t.draw((s) => draw(s, snap, ui, FRAME));

// A click on the `mem` column of the header sorts by it, and a second click on
// the same column turns the order round. Where that column is comes from the
// table's own widths rather than from a number written here, so this stays
// right when one of them changes.
const header = headerRow(ui);
const memColumn = columnCentre(ui, 3);
click(new Event("mouse", "", "", "left", memColumn, header, 0), ui, snap);
t.draw((s) => draw(s, snap, ui, FRAME));
click(new Event("mouse", "", "", "left", memColumn, header, 0), ui, snap);

// A click on a row selects it, and the wheel scrolls three rows at a time.
const nameColumn = columnCentre(ui, 1);
click(new Event("mouse", "", "", "left", nameColumn, header + 5, 0), ui, snap);
click(new Event("mouse", "", "", "wheelDown", nameColumn, header + 5, 0), ui, snap);

// And a click on the second tab, which the tab strip answers by walking its
// own titles rather than by remembering where it put them.
click(new Event("mouse", "", "", "left", ui.tabsArea.x + 12, ui.tabsArea.y, 0), ui, snap);

// Then the keyboard, which is the same state by another door.
key(new Event("key", "n", "n", "", 0, 0, 0), ui, snap.procs.length);
key(new Event("key", "down", "", "", 0, 0, 0), ui, snap.procs.length);

t.draw((s) => draw(s, snap, ui, FRAME));
t.close();
