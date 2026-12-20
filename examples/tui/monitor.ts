// A system monitor, in the shape btop has: per-core meters, memory, a network
// graph and a sortable table of every process, at whatever the terminal's size
// happens to be, driven by the keyboard and the mouse.
//
// It is here as a proof rather than as a toy. What it exercises that the golden
// scenes cannot is the loop: a frame every 700 milliseconds whether or not
// anything was typed, a resize taken mid-frame, a wheel that scrolls a thousand
// rows, and a click on a column header that sorts by it. `peekEvent` is what
// makes that one loop rather than two threads.
//
// Run it with `ferrits run examples/tui/monitor.ts`.
import { Clock, Terminal } from "ferrits:tui/widgets";
import { Sampler } from "./sysinfo.ts";
import { Ui, click, draw, key } from "./dashboard.ts";

const HISTORY = 240;
/// How often the machine is asked. Reading every process is the expensive part
/// and nothing on the screen changes faster than this is worth.
const INTERVAL = 700;
/// How often the screen is drawn, which is a different question: the meters
/// move between samples, so a frame is a step along that and not a new reading.
/// At 17 microseconds a frame this is a thousandth of a core.
const FRAME = 33;

const term = new Terminal().open("click");
const sampler = new Sampler(HISTORY);
const ui = new Ui();

let snap = sampler.sample(Date.now());
let last = Date.now();
let running = true;
const clock = new Clock(Date.now());

try {
  while (running) {
    // The seconds since the last frame, which is what every meter moves by. A
    // frame that took longer moves further, so the animation runs at the same
    // speed on a loaded machine as on an idle one and over a slow link as over
    // a fast one.
    const dt = clock.tick(Date.now());
    term.draw((s) => draw(s, snap, ui, dt));

    // One deadline for the whole loop, and it is the frame's and not the
    // sample's: a key arriving early redraws early, one that never arrives
    // still redraws on time, and the meters keep moving either way. That is
    // the whole reason this is `peekEvent` and not `pollEvent`.
    const e = term.waitFor(FRAME);
    if (e !== undefined) {
      if (e.isKey) running = key(e, ui, snap.procs.length);
      else if (e.isMouse) click(e, ui, snap);
      // A resize needs no handling of its own: the next frame reads the
      // terminal's size and every pane is laid out from it.
    }
    if (!ui.paused && Date.now() - last >= INTERVAL) {
      snap = sampler.sample(Date.now());
      last = Date.now();
    }
  }
} finally {
  // Whatever happened, the terminal goes back. `runtime/tui.c` registers the
  // same restore with `atexit`, so this is the tidy path rather than the only
  // one.
  term.close();
}
