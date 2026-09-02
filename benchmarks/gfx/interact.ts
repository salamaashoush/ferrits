// The UI, driven by synthetic input.
//
// `golden.ts` checks the marshalling and `coexist.ts` checks the timing;
// neither says anything about whether a control *responds*. That gap is not
// theoretical: `GuiTabBar` answers a bitmask and was read here as a value, so
// a mere selection change looked like a close request, and the wrapper
// invented a "which tab" that raygui never reported. Reading the source is how
// that was found and reading the source is also how it was nearly got wrong a
// second time -- a scan for the controls that set more than one result code
// matched lines that were commented out.
//
// raylib's automation events are what closes that. `playAutomationEvent` sets
// the input state directly, so a click at a point and a key going down are
// things this program can do to itself, and what a control answers is then a
// fact rather than a reading of raygui's source.
//
//     tsllvm run benchmarks/gfx/interact.ts

import {
  window, draw, gui, TextBuffer, mouse, input, Key,
  Rectangle, Vector2, AutomationEvent,
  playAutomationEvent, beginDrawing, endDrawing,
  RAYWHITE,
} from "tsllvm:gfx";

// From `AutomationEventType` in `rcore.c`, which raylib does not put in its
// header. Held here rather than guessed: a wrong code plays a different event
// and the test passes for the wrong reason.
const INPUT_KEY_UP = 1;
const INPUT_KEY_DOWN = 2;
const INPUT_MOUSE_BUTTON_UP = 5;
const INPUT_MOUSE_BUTTON_DOWN = 6;
const INPUT_MOUSE_POSITION = 7;

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

function play(type: number, a = 0, b = 0): void {
  const e = new AutomationEvent();
  e.frame = 0;
  e.type = type;
  e.params[0] = a;
  e.params[1] = b;
  playAutomationEvent(e);
}

function moveTo(p: Vector2): void {
  play(INPUT_MOUSE_POSITION, Math.round(p.x), Math.round(p.y));
}

window.open(320, 240, "interact", { undecorated: true });

// One frame, with whatever input was played into it still standing. The pair
// is written out rather than taken from `frame()` because the point is to
// control exactly what has been polled: `endDrawing` polls, and a poll after
// an event was played is what clears it.
function frameWith(body: () => void): void {
  beginDrawing();
  draw.clear(RAYWHITE);
  body();
  endDrawing();
}

// raylib needs a frame or two before its input state is settled.
for (let i = 0; i < 3; i++) frameWith(() => {});

// --------------------------------------------------------------- the mouse

const buttonRect = new Rectangle(40, 40, 120, 30);
const away = new Vector2(300, 220);

{
  moveTo(away);
  let pressed = false;
  frameWith(() => { pressed = gui.button(buttonRect, "OK"); });
  check("a button away from the pointer is not pressed", `${pressed}`, "false");
}

{
  // raygui presses on the button going *up* inside the bounds, which is what
  // every toolkit does: pressing and dragging off is a cancel.
  const centre = new Vector2(buttonRect.x + 60, buttonRect.y + 15);
  moveTo(centre);
  play(INPUT_MOUSE_BUTTON_DOWN, 0);
  let downFrame = false;
  frameWith(() => { downFrame = gui.button(buttonRect, "OK"); });
  check("a button is not pressed while the mouse is still down", `${downFrame}`, "false");

  play(INPUT_MOUSE_BUTTON_UP, 0);
  let upFrame = false;
  frameWith(() => { upFrame = gui.button(buttonRect, "OK"); });
  check("a button is pressed when the mouse comes up on it", `${upFrame}`, "true");
}

{
  // The mouse position the layer reports is the one that was played.
  moveTo(new Vector2(137, 91));
  frameWith(() => {});
  check("the pointer is where it was put", `${mouse.x},${mouse.y}`, "137,91");
}

// ------------------------------------------------------------ the checkbox

{
  const box = new Rectangle(40, 90, 20, 20);
  const centre = new Vector2(box.x + 10, box.y + 10);
  let on = false;
  moveTo(centre);
  play(INPUT_MOUSE_BUTTON_DOWN, 0);
  frameWith(() => { on = gui.checkBox(box, "", on); });
  play(INPUT_MOUSE_BUTTON_UP, 0);
  frameWith(() => { on = gui.checkBox(box, "", on); });
  check("a checkbox clicked is on", `${on}`, "true");

  moveTo(away);
  frameWith(() => { on = gui.checkBox(box, "", on); });
  check("a checkbox left alone stays on", `${on}`, "true");
}

// ------------------------------------------------------------ the text box
//
// A text box activates on the mouse going **down**, where a button activates on
// it coming **up**: `GUI_BUTTON_PRESSED` and `GUI_BUTTON_RELEASED` are
// different macros in raygui and the two controls use different ones. That is
// worth a test of its own, because it is the sort of difference a wrapper
// smooths over by accident.

{
  const field = new Rectangle(40, 130, 200, 26);
  const buffer = new TextBuffer(32, "ab");
  const centre = new Vector2(field.x + 100, field.y + 13);

  moveTo(away);
  let away_ = false;
  frameWith(() => { away_ = gui.textBox(field, buffer, false).toggled; });
  check("a text box away from the pointer is not toggled", `${away_}`, "false");

  moveTo(centre);
  play(INPUT_MOUSE_BUTTON_DOWN, 0);
  let down = false;
  frameWith(() => { down = gui.textBox(field, buffer, false).toggled; });
  check("a text box toggles on the mouse going down", `${down}`, "true");
  play(INPUT_MOUSE_BUTTON_UP, 0);
  frameWith(() => { gui.textBox(field, buffer, true); });

  // What the *content* does under typing is not something this program can
  // check. raylib fills its character queue from the platform's own callback
  // and no automation event writes to it, so a letter cannot be typed here;
  // backspace can be played but reaches raygui's own cursor index, which is
  // its state and not this layer's. What is this layer's is that the buffer
  // handed over is the buffer read back, unchanged by frames that edited
  // nothing -- which is the boundary, and is what a wrapper can get wrong.
  moveTo(away);
  for (let i = 0; i < 3; i++) frameWith(() => { gui.textBox(field, buffer, true); });
  check("the buffer survives being edited in place", buffer.text, "ab");
  buffer.text = "changed";
  frameWith(() => { gui.textBox(field, buffer, true); });
  check("a buffer written between frames is what raygui sees", buffer.text, "changed");
}

// ------------------------------------------------------------ the keyboard

{
  play(INPUT_KEY_DOWN, Key.Space);
  frameWith(() => {});
  check("a key played down is down", `${input.down(Key.Space)}`, "true");
  play(INPUT_KEY_UP, Key.Space);
  frameWith(() => {});
  check("a key played up is up", `${input.up(Key.Space)}`, "true");
}

window.close();
console.log(failures === 0 ? "\ninteract: ok" : `\ninteract: ${failures} failed`);
if (failures > 0) process.exit(1);
