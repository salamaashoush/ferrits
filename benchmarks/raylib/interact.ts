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
//     ferrits run benchmarks/raylib/interact.ts

import { window, draw, gui, TextBuffer, mouse, input, Key, AutomationEvent, playAutomationEvent, beginDrawing, endDrawing } from "@ferrits/raylib";
import { Rectangle, Vector2 } from "@ferrits/math/linear";
import { Color, RAYWHITE } from "@ferrits/math/colors";

// From `AutomationEventType` in `rcore.c`, which raylib does not put in its
// header. Held here rather than guessed: a wrong code plays a different event
// and the test passes for the wrong reason.
const INPUT_KEY_UP = 1;
const INPUT_KEY_DOWN = 2;
const INPUT_MOUSE_BUTTON_UP = 5;
const INPUT_MOUSE_BUTTON_DOWN = 6;
const INPUT_MOUSE_POSITION = 7;

// raygui's own control and property ids, for the two layout rules below. Read
// from raygui rather than assumed: the first attempt at this test clicked
// where the geometry looked as though it should be and selected nothing.
const TOGGLE = 3;
const TABBAR = 11;
const GROUP_PADDING = 16;
const TAB_ITEMS_WIDTH = 16;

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

// ------------------------------------------------------------ the toggles

// A click means drawing the control on the frame the button goes down and on
// the frame it comes up, because an immediate-mode control only exists while
// it is being drawn.
function clickOn(at: Vector2, body: () => void): void {
  moveTo(at);
  play(INPUT_MOUSE_BUTTON_DOWN, 0);
  frameWith(body);
  play(INPUT_MOUSE_BUTTON_UP, 0);
  frameWith(body);
  moveTo(away);
  frameWith(body);
}

{
  const r = new Rectangle(40, 40, 100, 24);
  let on = false;
  clickOn(new Vector2(90, 52), () => { on = gui.toggle(r, "T", on); });
  check("a toggle clicked is on", `${on}`, "true");
  clickOn(new Vector2(90, 52), () => { on = gui.toggle(r, "T", on); });
  check("a toggle clicked again is off", `${on}`, "false");
}

{
  // A toggle group's rectangle is **one item's** size and not the group's,
  // unless `GROUP_WIDTH_FULL` is set, which it is not by default. So the
  // second segment starts a whole width plus the padding along, which is not
  // where anybody would first click looking for it. Queried rather than
  // written down, because both are style values a program may change.
  const r = new Rectangle(40, 40, 150, 24);
  const pad = gui.getStyle(TOGGLE, GROUP_PADDING);
  let which = 0;
  clickOn(new Vector2(r.x + r.width + pad + 10, 52), () => {
    which = gui.toggleGroup(r, "One;Two;Three", which);
  });
  check("a toggle group selects the segment clicked", `${which}`, "1");

  // And the first segment is where the rectangle says, which is the half of
  // the rule that is not surprising.
  clickOn(new Vector2(r.x + 10, 52), () => {
    which = gui.toggleGroup(r, "One;Two;Three", which);
  });
  check("a toggle group\'s first segment is at its origin", `${which}`, "0");
}

// ------------------------------------------------------------- the numbers

{
  // A slider responds to the button being held rather than to a click, which
  // is what makes dragging one work at all.
  const r = new Rectangle(40, 40, 200, 20);
  let v = 0;
  moveTo(new Vector2(40 + 150, 50));
  play(INPUT_MOUSE_BUTTON_DOWN, 0);
  for (let i = 0; i < 2; i++) frameWith(() => { v = gui.slider(r, v, 0, 100); });
  play(INPUT_MOUSE_BUTTON_UP, 0);
  frameWith(() => { v = gui.slider(r, v, 0, 100); });
  // Three quarters along, allowing for the handle's own width.
  check("a slider follows the pointer", `${v > 60 && v < 90}`, "true");
}

// --------------------------------------------------------------- the lists

{
  const r = new Rectangle(40, 40, 160, 90);
  let index = 0;
  let scroll = 0;
  const items = ["alpha", "beta", "gamma"];
  // The second row down, at raygui's default row height.
  clickOn(new Vector2(120, 40 + 36), () => {
    const out = gui.listOf(r, items, scroll, index);
    index = out.index;
    scroll = out.scroll;
  });
  check("a list selects the row clicked", `${index}`, "1");
}

// ----------------------------------------------------------- the tab bar
//
// The one that had the bug: a selection change and a close request are
// different bits, and reading the return as a value made the first look like
// the second. Clicking a tab must change the active one and ask to close
// nothing.

{
  // A tab is a fixed width raygui keeps in its own style, not a share of the
  // bar: four tabs in a 240-pixel bar overflow it rather than shrink.
  const r = new Rectangle(40, 40, 400, 26);
  const tabWidth = gui.getStyle(TABBAR, TAB_ITEMS_WIDTH);
  let active = 0;
  let scroll = 0;
  let closed = false;
  let changed = false;
  clickOn(new Vector2(r.x + tabWidth + 4 + 20, 52), () => {
    const out = gui.tabsOf(r, ["One", "Two", "Three"], scroll, active);
    active = out.active;
    scroll = out.scroll;
    if (out.closeRequested) closed = true;
    if (out.changed) changed = true;
  });
  check("a tab clicked becomes active", `${active}`, "1");
  check("selecting a tab reports a change", `${changed}`, "true");
  check("selecting a tab is not a close request", `${closed}`, "false");
}

// ------------------------------------------------------------ the pickers

{
  // A combo box steps to the next item on each click and wraps.
  const r = new Rectangle(40, 40, 140, 24);
  let which = 0;
  clickOn(new Vector2(100, 52), () => {
    which = gui.comboBox(r, "One;Two;Three", which);
  });
  check("a combo box steps on", `${which}`, "1");
}

{
  // A dropdown is the one control whose openness the caller keeps, because an
  // immediate-mode control holds no state of its own.
  const r = new Rectangle(40, 40, 140, 24);
  let index = 0;
  let open = false;
  clickOn(new Vector2(100, 52), () => {
    const out = gui.dropdown(r, "One;Two;Three", index, open);
    index = out.index;
    open = out.open;
  });
  check("a dropdown opens when clicked", `${open}`, "true");
}

{
  // A value box toggles edit mode on the mouse going down, as a text box does.
  const r = new Rectangle(40, 40, 100, 24);
  let v = 7;
  let toggled = false;
  moveTo(new Vector2(90, 52));
  play(INPUT_MOUSE_BUTTON_DOWN, 0);
  frameWith(() => {
    const out = gui.valueBox(r, "", v, 0, 100, false);
    v = out.value;
    if (out.toggled) toggled = true;
  });
  play(INPUT_MOUSE_BUTTON_UP, 0);
  frameWith(() => { gui.valueBox(r, "", v, 0, 100, true); });
  moveTo(away);
  check("a value box toggles on the mouse going down", `${toggled}`, "true");
  check("a value box keeps its value", `${v}`, "7");
}

{
  // A colour picker answers a colour and leaves the caller's alone: the
  // wrapper copies in, because raygui writes through a `Color *`.
  const r = new Rectangle(40, 40, 120, 120);
  const before = new Color(10, 20, 30, 255);
  let after = before;
  frameWith(() => { after = gui.colourPicker(r, "", before); });
  check("a colour picker left alone answers what it was given",
        after.rgba.toString(16), before.rgba.toString(16));
  check("a colour picker does not write through its argument",
        before.rgba.toString(16), "a141eff");
}

{
  // A hue bar and an alpha bar answer a number in their own range.
  const r = new Rectangle(40, 40, 24, 200);
  let hue = 180;
  frameWith(() => { hue = gui.hueBar(r, "", hue); });
  check("a hue bar left alone keeps its hue", `${Math.round(hue)}`, "180");
  let alpha = 0.5;
  frameWith(() => { alpha = gui.alphaBar(r, "", alpha); });
  check("an alpha bar left alone keeps its alpha", `${alpha}`, "0.5");
}

// ------------------------------------------------------------ the containers

{
  // A window box's close corner is a button at its top right.
  const r = new Rectangle(40, 40, 200, 120);
  let closed = false;
  const corner = new Vector2(r.x + r.width - 12, r.y + 12);
  moveTo(corner);
  play(INPUT_MOUSE_BUTTON_DOWN, 0);
  frameWith(() => { gui.windowBox(r, "Title"); });
  play(INPUT_MOUSE_BUTTON_UP, 0);
  frameWith(() => { if (gui.windowBox(r, "Title")) closed = true; });
  moveTo(away);
  check("a window box closes on its corner", `${closed}`, "true");
}

{
  // A scroll panel answers where it is scrolled to and what is visible.
  const r = new Rectangle(40, 40, 200, 120);
  const content = new Rectangle(0, 0, 400, 400);
  let view = new Rectangle(0, 0, 0, 0);
  frameWith(() => {
    view = gui.scrollPanel(r, "", content, new Vector2(0, 0)).view;
  });
  check("a scroll panel answers a view inside its bounds",
        `${view.width > 0 && view.width <= r.width}`, "true");
}

{
  // A grid answers the cell under the pointer, or a negative pair outside it.
  const r = new Rectangle(40, 40, 200, 200);
  let cell = new Vector2(0, 0);
  moveTo(new Vector2(40 + 75, 40 + 125));
  frameWith(() => { cell = gui.grid(r, "", 50, 2); });
  check("a grid answers the cell under the pointer", `${cell.x},${cell.y}`, "1,2");
}

{
  // A message box answers -1 until a button is pressed.
  const r = new Rectangle(40, 40, 240, 120);
  let answer = 0;
  frameWith(() => { answer = gui.messageBox(r, "T", "M", "Yes;No"); });
  check("a message box left alone is still open", `${answer}`, "-1");
}

// The controls with nothing to answer still have to draw without falling over.
{
  const r = new Rectangle(40, 40, 160, 24);
  frameWith(() => {
    gui.label(r, "label");
    gui.line(r, "line");
    gui.panel(r, "panel");
    gui.groupBox(r, "group");
    gui.statusBar(r, "status");
    gui.dummy(r, "dummy");
    gui.progressBar(r, 0.5, 0, 1);
    gui.sliderBar(r, 0.5, 0, 1);
  });
  check("the controls that answer nothing still draw", "drew", "drew");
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
