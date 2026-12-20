import { Window } from "ferrits:window";
import { document, HTMLCanvasElement, HTMLTextAreaElement, InputEvent, KeyboardEvent, PointerEvent, WheelEvent } from "ferrits:dom";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

const first = new Window({ width: 160, height: 100, title: "Salama", highDpi: false });
const second = new Window({ width: 80, height: 60, visible: false, highDpi: false });
check(first.id !== second.id && !first.closed && !second.closed, "independent window IDs");
check(first.width === 160 && first.pixelWidth === 160 && first.scale === 1, "window dimensions");
check(first.title === "Salama" && !second.visible, "window properties");
first.title = "Salama's canvas";
check(first.title === "Salama's canvas", "title update");
const canvas = HTMLCanvasElement.from(document.getElementById("ferrits")!);
while (first.pollEvent() !== null) {}
const a = first.nextEvent();
const b = first.nextEvent();
let refused = false;
try { first.pollEvent(); } catch { refused = true; }
check(refused, "poll must not overtake promise readers");
canvas.dispatchEvent(new KeyboardEvent("keydown", { key: "s", code: "KeyS", shiftKey: true, repeat: true }));
canvas.dispatchEvent(new KeyboardEvent("keyup", { key: "s", code: "KeyS" }));
const down = await a;
const up = await b;
check(down !== null && down.type === "keyDown" && down.windowId === first.id, "first FIFO event");
check(down !== null && down.key === "s" && down.code === "KeyS" && down.repeat && down.modifiers === 1, "keyboard payload");
check(up !== null && up.type === "keyUp" && !up.repeat, "second FIFO event");
check(second.pollEvent() === null, "events isolated from another window");

canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: 42, pointerType: "pen", pressure: 0.5, clientX: 12.5, clientY: 23.25 }));
const pointer = first.pollEvent();
check(pointer !== null && pointer.type === "penMove" && pointer.pointerId === 42n && pointer.pressure === 0.5, "pointer payload");
canvas.dispatchEvent(new PointerEvent("pointermove", { pointerId: -1, pointerType: "pen" }));
check(first.pollEvent()?.pointerId === -1n, "signed browser pointer ID");
canvas.dispatchEvent(new WheelEvent("wheel", { deltaX: 1.5, deltaY: -2.25, deltaMode: 1 }));
const wheel = first.pollEvent();
check(wheel !== null && wheel.type === "wheel" && wheel.deltaUnit === "line" && wheel.deltaX === 1.5 && wheel.deltaY === -2.25, "wheel units and fractions");
first.resize(120, 90);
check(first.width === 120 && first.height === 90, "resize");
while (first.pollEvent() !== null) {}
for (let i = 0; i < 3; i++) {
  first.startTextInput(1, 2, 20, 10);
  const input = HTMLTextAreaElement.from(document.querySelector("textarea[aria-label='Text input']")!);
  input.value = "Salama";
  input.dispatchEvent(new InputEvent("input", { data: null, inputType: "insertFromPaste" }));
  const text = first.pollEvent();
  check(text !== null && text.type === "textInput" && text.text === "Salama", "committed text input");
  check(text !== null && text.start === -1 && text.length === -1 && text.candidates.length === 0, "unknown IME fields");
  first.stopTextInput();
  check(first.pollEvent() === null, "text input listeners were not duplicated");
}
let unsupported = false;
try { first.minimize(); }
catch (error) { unsupported = error instanceof Error && error.name === "NotSupportedError"; }
check(unsupported, "unsupported native control is explicit");
const closing = first.nextEvent();
first.close();
check(await closing === null && first.closed && first.pollEvent() === null, "close drains pending reads");
check(!second.closed && second.width === 80, "peer survives close");
check(document.getElementById("ferrits") !== null, "embedding canvas preserved");
second.close();
first.close();
console.log("window: ok");
