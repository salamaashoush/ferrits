// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// What a byte sequence decodes to, which is as much a contract as what a frame
// draws and which nothing else here can see. `input.keys` beside this file is
// what the harness types at it.
//
// Two things this pins, both of which were wrong and neither of which any
// amount of looking at the screen would have shown. termbox marks *every* C0
// byte a control key, so tab arrived as ctrl-tab, return as ctrl-enter and
// backspace as ctrl-backspace; and the control bit was then added a second
// time for the letters, so ctrl-C came out as shift-C. A key with a name of
// its own is that key, and node's `keypress` says the same.
import { Terminal } from "ferrits:tui/widgets";

const t = new Terminal().open("hover");
const out = process.stdout;
let seen = 0;

// Every event the harness sends, then stop. A count rather than a sentinel,
// because a sentinel is one more thing to decode correctly.
while (seen < 13) {
  const e = t.waitFor(600);
  if (e === undefined) break;
  seen++;
  const mods =
    (e.ctrl ? "c" : "-") + (e.alt ? "a" : "-") + (e.shift ? "s" : "-") +
    (e.motion ? "m" : "-");
  out.write(
    `${e.type} name=${e.name} ch=${e.ch} mods=${mods} binding=${e.binding} ` +
      `btn=${e.button} at=${e.x},${e.y} press=${e.isPress} drag=${e.isDrag} ` +
      `hover=${e.isHover} wheel=${e.wheel}\n`,
  );
}
t.close();
