// raygui, as an immediate-mode UI a TypeScript program can write.
//
// raygui in C threads its state through out-parameters: `GuiCheckBox` takes a
// `bool *`, `GuiSlider` a `float *`, `GuiDropdownBox` an `int *`, and every
// caller has to keep a one-element array around to point at. That is C's only
// option and it is miserable to write.
//
// Here a control **answers its new value**:
//
//     state.sound = gui.checkBox(r, "Sound", state.sound);
//     state.volume = gui.slider(r2, state.volume, 0, 100);
//     if (gui.button(r3, "Save")) save();
//
// which is the shape a TypeScript program already writes everything else in.
// The one-element arrays still exist -- they have to, raygui writes through
// them -- but there is one of each at module scope rather than one per control
// per frame, so this allocates nothing while a panel is being drawn.
//
// The controls that genuinely have two answers, a value and whether editing
// finished, return a small record saying both.

import * as raw from "./raw/gui";
import { Rectangle, Vector2 } from "@ferrits/math/linear";
import { Color } from "@ferrits/math/colors";
import { Font } from "./assets";

// The out-parameters, one each, reused. Nothing here is re-entrant, which is
// true of an immediate-mode UI by construction: one control is drawn at a time.
const I = new Int32Array(1);
const F = new Float32Array(1);
const B = new Uint8Array(1);
const V = new Float32Array(2);
const R = new Float32Array(4);

/// What a control did this frame. raygui answers a bitmask, not a value:
/// nothing, pressed, the value changed, and a tab close was asked for.
export const enum Result {
  None = 0,
  Pressed = 1,
  Changed = 2,
  TabClose = 4,
}

// The bits a control sets.
//
// One control sets more than one: `GuiTabBarEx` reports a selection change and
// a close request on different bits, and reading its return as a value made a
// mere change look like a close. Every other control here sets exactly one, so
// the masks below read the same as `!== 0` would; they are written as masks
// anyway, because which of these is true is raygui's to change and a `!== 0`
// that is right by accident says nothing about why.
const PRESSED = 1;
const CHANGED = 2;
const TAB_CLOSE = 4;

/// A text field's answer.
///
/// One bit, and that is raygui's doing rather than a simplification here: every
/// `RESULT_CHANGED` in `GuiTextBox` is commented out in the vendored source, so
/// it reports a click into or out of the field and says nothing about a
/// keystroke. Reading the text is how a program sees an edit.
export interface TextResult {
  text: string;
  /// The field was clicked into or out of, which is what toggles edit mode.
  toggled: boolean;
}

/// A number field's answer, on the same one bit.
export interface ValueResult {
  value: number;
  toggled: boolean;
}

/// A dropdown's answer: which item, and whether it is open.
export interface DropdownResult {
  index: number;
  open: boolean;
}

/// A list view's answer.
export interface ListResult {
  index: number;
  scroll: number;
  focus: number;
}

/// A tab bar's answer.
///
/// raygui reports a close **request** and not which tab: the close button is
/// only drawn on the active tab, so `active` is the one there, but a middle
/// click closes whichever the pointer is over and says nothing about it. What
/// comes back is therefore what raygui knows and no more.
export interface TabResult {
  active: number;
  scroll: number;
  /// The active tab changed this frame.
  changed: boolean;
  /// A close was asked for. Removing the tab is the caller's to do.
  closeRequested: boolean;
}

class Gui {
  // -------------------------------------------------------------- the state

  enable(): void { raw.guiEnable(); }
  disable(): void { raw.guiDisable(); }
  /// Nothing under the lock responds, which is what a modal dialog needs the
  /// rest of the screen to do.
  lock(): void { raw.guiLock(); }
  unlock(): void { raw.guiUnlock(); }
  get locked(): boolean { return raw.guiIsLocked(); }
  set alpha(v: number) { raw.guiSetAlpha(v); }
  set font(f: Font) { raw.guiSetFont(f.raw); }

  /// One property of one control class, which is how raygui is themed.
  /// `control` `0` is every control at once. The constants are raygui's own
  /// and are in `ferrits:raylib/raylib`.
  setStyle(control: number, property: number, value: number): void {
    raw.guiSetStyle(control, property, value);
  }
  getStyle(control: number, property: number): number {
    return raw.guiGetStyle(control, property);
  }
  /// A colour property, which raygui stores as a packed integer in the same
  /// 0xRRGGBBAA order `Color` uses.
  setColour(control: number, property: number, c: Color): void {
    raw.guiSetStyle(control, property, c.rgba);
  }
  loadStyle(path: string): void { raw.guiLoadStyle(path); }
  loadDefaultStyle(): void { raw.guiLoadStyleDefault(); }

  tooltip(text: string): void {
    raw.guiEnableTooltip();
    raw.guiSetTooltip(text);
  }
  noTooltip(): void { raw.guiDisableTooltip(); }

  /// `#131#Save` puts raygui's icon 131 in front of the label. This spells it
  /// so nobody has to remember the format.
  icon(id: number, text = ""): string { return raw.guiIconText(id, text); }
  set iconScale(v: number) { raw.guiSetIconScale(v); }
  drawIcon(id: number, at: Vector2, size: number, color: Color): void {
    raw.guiDrawIcon(id, at.x, at.y, size, color);
  }
  textWidth(text: string): number { return raw.guiGetTextWidth(text); }

  // ------------------------------------------------------------- containers

  /// A titled panel with a close button. `true` where the close was clicked.
  windowBox(bounds: Rectangle, title: string): boolean {
    return raw.guiWindowBox(bounds, title) !== 0;
  }
  groupBox(bounds: Rectangle, text: string): void { raw.guiGroupBox(bounds, text); }
  line(bounds: Rectangle, text = ""): void { raw.guiLine(bounds, text); }
  panel(bounds: Rectangle, text = ""): void { raw.guiPanel(bounds, text); }

  /// A panel with scrollbars. Answers the scroll offset and the visible
  /// rectangle, which is what the contents have to be clipped and offset by.
  scrollPanel(bounds: Rectangle, text: string, content: Rectangle,
              scroll: Vector2): { scroll: Vector2; view: Rectangle } {
    V[0] = scroll.x;
    V[1] = scroll.y;
    raw.guiScrollPanel(bounds, text, content, V, R);
    return {
      scroll: new Vector2(V[0]!, V[1]!),
      view: new Rectangle(R[0]!, R[1]!, R[2]!, R[3]!),
    };
  }

  // ---------------------------------------------------------------- basics

  label(bounds: Rectangle, text: string): void { raw.guiLabel(bounds, text); }
  button(bounds: Rectangle, text: string): boolean {
    return raw.guiButton(bounds, text) !== 0;
  }
  /// A button drawn as a link rather than a box.
  labelButton(bounds: Rectangle, text: string): boolean {
    return raw.guiLabelButton(bounds, text) !== 0;
  }
  statusBar(bounds: Rectangle, text: string): void { raw.guiStatusBar(bounds, text); }
  /// A placeholder box, for laying out a panel before its contents exist.
  dummy(bounds: Rectangle, text = ""): void { raw.guiDummyRec(bounds, text); }

  // --------------------------------------------------------------- toggles

  /// Answers whether it is on now.
  toggle(bounds: Rectangle, text: string, active: boolean): boolean {
    B[0] = active ? 1 : 0;
    raw.guiToggle(bounds, text, B);
    return B[0] !== 0;
  }
  checkBox(bounds: Rectangle, text: string, checked: boolean): boolean {
    B[0] = checked ? 1 : 0;
    raw.guiCheckBox(bounds, text, B);
    return B[0] !== 0;
  }
  /// A row of toggles of which one is on. `items` is separated by `;`:
  /// `"One;Two;Three"`. Answers which is on.
  ///
  /// **`bounds` is one item's size, not the row's.** raygui divides the width
  /// among the items only when `GROUP_WIDTH_FULL` is set, and it is not by
  /// default, so a 150-wide rectangle with three items is a row 460 wide and
  /// the second item starts a whole width plus `GROUP_PADDING` along. Set the
  /// style, or give one item's width and expect the row to be longer.
  toggleGroup(bounds: Rectangle, items: string, active: number): number {
    I[0] = active;
    raw.guiToggleGroup(bounds, items, I);
    return I[0]!;
  }
  /// The same, drawn as a sliding pill.
  toggleSlider(bounds: Rectangle, items: string, active: number): number {
    I[0] = active;
    raw.guiToggleSlider(bounds, items, I);
    return I[0]!;
  }
  /// A closed list. Answers which is chosen.
  comboBox(bounds: Rectangle, items: string, active: number): number {
    I[0] = active;
    raw.guiComboBox(bounds, items, I);
    return I[0]!;
  }
  /// A list that opens. `open` has to be kept by the caller, because whether
  /// it is open is state and an immediate-mode control holds none.
  dropdown(bounds: Rectangle, items: string, index: number,
           open: boolean): DropdownResult {
    I[0] = index;
    const clicked = raw.guiDropdownBox(bounds, items, I, open) !== 0;
    return { index: I[0]!, open: clicked ? !open : open };
  }

  // ---------------------------------------------------------------- numbers

  slider(bounds: Rectangle, value: number, min: number, max: number,
         left = "", right = ""): number {
    F[0] = value;
    raw.guiSlider(bounds, left, right, F, min, max);
    return F[0]!;
  }
  /// The same, drawn filled from the left, which reads as a level rather than
  /// as a position.
  sliderBar(bounds: Rectangle, value: number, min: number, max: number,
            left = "", right = ""): number {
    F[0] = value;
    raw.guiSliderBar(bounds, left, right, F, min, max);
    return F[0]!;
  }
  /// Not editable: a readout.
  progressBar(bounds: Rectangle, value: number, min: number, max: number,
              left = "", right = ""): number {
    F[0] = value;
    raw.guiProgressBar(bounds, left, right, F, min, max);
    return F[0]!;
  }
  /// An integer with arrows. `edit` is whether the field has focus, which the
  /// caller keeps.
  spinner(bounds: Rectangle, text: string, value: number, min: number, max: number,
          edit: boolean): ValueResult {
    I[0] = value;
    const r = raw.guiSpinner(bounds, text, I, min, max, edit);
    return { value: I[0]!, toggled: (r & PRESSED) !== 0 };
  }
  valueBox(bounds: Rectangle, text: string, value: number, min: number, max: number,
           edit: boolean): ValueResult {
    I[0] = value;
    const r = raw.guiValueBox(bounds, text, I, min, max, edit);
    return { value: I[0]!, toggled: (r & PRESSED) !== 0 };
  }

  // ------------------------------------------------------------------- text

  /// An editable field. The buffer is the caller's because raygui edits it in
  /// place; `TextBuffer` below is what to keep one in.
  textBox(bounds: Rectangle, buffer: TextBuffer, edit: boolean): TextResult {
    const r = raw.guiTextBox(bounds, buffer.bytes, buffer.capacity, edit);
    return { text: buffer.text, toggled: (r & PRESSED) !== 0 };
  }

  // ------------------------------------------------------------------ lists

  /// A scrolling list. `items` is separated by `;`.
  listView(bounds: Rectangle, items: string, scroll: number, index: number): ListResult {
    I[0] = scroll;
    scratch2[0] = index;
    raw.guiListView(bounds, items, I, scratch2);
    return { index: scratch2[0]!, scroll: I[0]!, focus: -1 };
  }

  /// The same, from a `string[]` rather than a `;`-separated string, which is
  /// what a list built at run time has. Answers which is chosen, where the
  /// list is scrolled to, and which the mouse is over.
  listOf(bounds: Rectangle, items: string[], scroll: number, index: number): ListResult {
    L[0] = scroll;
    L[1] = index;
    L[2] = -1;
    raw.guiListViewEx(bounds, items, L);
    return { index: L[1]!, scroll: L[0]!, focus: L[2]! };
  }

  /// A row of tabs from a `string[]`.
  tabsOf(bounds: Rectangle, items: string[], scroll: number, active: number): TabResult {
    L[0] = scroll;
    L[1] = active;
    L[2] = -1;
    const r = raw.guiTabBarEx(bounds, items, L);
    return {
      active: L[1]!,
      scroll: L[0]!,
      changed: (r & CHANGED) !== 0,
      closeRequested: (r & TAB_CLOSE) !== 0,
    };
  }

  // ------------------------------------------------------------------ icons

  /// The icon set raygui draws from: 512 icons of 16x16 bits, eight words
  /// each, as a copy. `guiLoadIcons` is what changes the set it uses.
  get icons(): Uint32Array { return raw.guiGetIcons(); }

  /// An `.rgi` icon set. The icons go into raygui; the names come back where
  /// the file has them, and an empty list where it does not.
  loadIcons(path: string, withNames = true): string[] {
    return raw.guiLoadIcons(path, withNames);
  }
  loadIconsFromMemory(data: Uint8Array, withNames = true): string[] {
    return raw.guiLoadIconsFromMemory(data, withNames);
  }

  /// A row of tabs with a close button on each.
  ///
  /// **A tab is a fixed width**, `TAB_ITEMS_WIDTH` in raygui's style and 160
  /// by default, and not a share of `bounds`: four tabs in a 240-pixel bar
  /// overflow it rather than shrink to fit. `bounds.width` is what the bar is
  /// clipped and scrolled within.
  tabBar(bounds: Rectangle, items: string, scroll: number, active: number): TabResult {
    I[0] = scroll;
    scratch2[0] = active;
    const r = raw.guiTabBar(bounds, items, I, scratch2);
    return {
      active: scratch2[0]!,
      scroll: I[0]!,
      changed: (r & CHANGED) !== 0,
      closeRequested: (r & TAB_CLOSE) !== 0,
    };
  }

  /// A grid, and which cell the mouse is over.
  grid(bounds: Rectangle, text: string, spacing: number, subdivisions: number): Vector2 {
    raw.guiGrid(bounds, text, spacing, subdivisions, V);
    return new Vector2(V[0]!, V[1]!);
  }

  // ----------------------------------------------------------------- dialogs

  /// A modal box. Answers which button was pressed counting from one, `0`
  /// where the close corner was clicked, and `-1` while it is still open.
  messageBox(bounds: Rectangle, title: string, message: string,
             buttons: string): number {
    I[0] = -1;
    const r = raw.guiMessageBox(bounds, title, message, buttons, I);
    return r > 0 ? I[0]! : -1;
  }

  // ------------------------------------------------------------------ colour

  /// raygui writes the chosen colour back through a `Color *`, which the
  /// generated layer takes as a `Color` it mutates in place. A copy goes in so
  /// the caller's colour is not changed under it, and the copy comes back.
  colourPicker(bounds: Rectangle, text: string, c: Color): Color {
    const out = Color.of(c.rgba);
    raw.guiColorPicker(bounds, text, out);
    return out;
  }

  colourPanel(bounds: Rectangle, text: string, c: Color): Color {
    const out = Color.of(c.rgba);
    raw.guiColorPanel(bounds, text, out);
    return out;
  }

  alphaBar(bounds: Rectangle, text: string, alpha: number): number {
    F[0] = alpha;
    raw.guiColorBarAlpha(bounds, text, F);
    return F[0]!;
  }

  hueBar(bounds: Rectangle, text: string, hue: number): number {
    F[0] = hue;
    raw.guiColorBarHue(bounds, text, F);
    return F[0]!;
  }
}

const scratch2 = new Int32Array(1);
// scroll, active and focus, which is what the `Ex` controls thread through.
const L = new Int32Array(3);

/// A text field's storage.
///
/// raygui edits the bytes in place, so a field needs a buffer that outlives
/// the frame; a `string` cannot be one, being immutable here. This is that
/// buffer with the encoding and the NUL termination taken care of.
export class TextBuffer {
  readonly bytes: Uint8Array;
  readonly capacity: number;

  constructor(capacity = 128, initial = "") {
    this.capacity = capacity;
    this.bytes = new Uint8Array(capacity);
    this.text = initial;
  }

  /// What is in it, decoded. Stops at the first NUL, which is where raygui
  /// ends the string.
  get text(): string {
    let end = 0;
    while (end < this.bytes.length && this.bytes[end] !== 0) end++;
    return new TextDecoder().decode(this.bytes.subarray(0, end));
  }

  set text(v: string) {
    const encoded = new TextEncoder().encode(v);
    const n = Math.min(encoded.length, this.capacity - 1);
    for (let i = 0; i < n; i++) this.bytes[i] = encoded[i]!;
    for (let i = n; i < this.capacity; i++) this.bytes[i] = 0;
  }

  get length(): number { return this.text.length; }
  clear(): void { this.text = ""; }
}

export const gui = new Gui();
