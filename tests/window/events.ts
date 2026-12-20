import { strictEqual } from "node:assert";
import { dlopen } from "node:ffi";
import { Window, type WindowEvent } from "ferrits:window";

const window = new Window({ width: 100, height: 80, visible: false, title: "salama typed events" });
strictEqual(window.width, 100);
strictEqual(window.height, 80);
while (window.pollEvent() !== null) {}

const { lib, functions } = dlopen(process.env.FERRITS_WINDOW_TEST_LIBRARY!, {
  window_test_send: { arguments: [], return: "int32" },
});
strictEqual(functions.window_test_send(), 14);

const records: WindowEvent[] = [];
for (;;) {
  const event = window.pollEvent();
  if (event === null) break;
  strictEqual(event.windowId, window.id);
  strictEqual(Number.isFinite(event.timeStamp), true);
  records.push(event);
}
strictEqual(records.length, 14);
const types = ["keyDown", "keyUp", "textInput", "composition", "composition",
  "compositionCandidates", "pointerMove", "wheel", "dropText", "touchDown", "touchUp", "closeRequest", "pointerDown", "pointerUp"];
for (let i = 0; i < types.length; i++) strictEqual(records[i]!.type, types[i]);

const down = records[0]!;
strictEqual(down.code, "KeyA");
strictEqual(down.key, "A");
strictEqual(down.modifiers, 63);
strictEqual(down.repeat, true);
strictEqual(down.deviceId, 0xfedcba98n);
strictEqual(down.pointerId, 0n);
strictEqual(down.candidateHorizontal, false);
const up = records[1]!;
strictEqual(up.code, "KeyA");
strictEqual(up.key, "A");
strictEqual(up.modifiers, 16);
strictEqual(up.repeat, false);
strictEqual(up.deviceId, down.deviceId);

const text = records[2]!;
strictEqual(text.text, "A\u00e9\u20ac\u{10348}");
strictEqual(text.text.length, 5);
const composition = records[3]!;
strictEqual(composition.text, "a\u{10348}\u00e9\u{10349}z");
strictEqual(composition.text.length, 7);
strictEqual(composition.start, 3);
strictEqual(composition.length, 3);
strictEqual(composition.text.slice(composition.start, composition.start + composition.length), "\u00e9\u{10349}");
strictEqual(records[4]!.text, composition.text);
strictEqual(records[4]!.start, -1);
strictEqual(records[4]!.length, -1);
const candidates = records[5]!;
strictEqual(candidates.candidateIndex, 2);
strictEqual(candidates.candidateHorizontal, true);
strictEqual(candidates.candidates.length, 3);
strictEqual(candidates.candidates[0], "salama");
strictEqual(candidates.candidates[1], "\u{10348}");
strictEqual(candidates.candidates[2], "\u00e9");

const motion = records[6]!;
strictEqual(motion.x, 12.5);
strictEqual(motion.y, -4.25);
strictEqual(motion.deltaX, 1.5);
strictEqual(motion.deltaY, -2.5);
strictEqual(motion.deltaUnit, "pixel");
strictEqual(motion.buttons, 5);
strictEqual(motion.deviceId, 0xf1234567n);
const wheel = records[7]!;
strictEqual(wheel.x, 33.5);
strictEqual(wheel.y, 17.25);
strictEqual(wheel.deltaX, -1.5);
strictEqual(wheel.deltaY, 2.25);
strictEqual(wheel.deltaUnit, "step");
strictEqual(wheel.deviceId, 123n);
const drop = records[8]!;
strictEqual(drop.text, "salama\r\n\u{10348}");
strictEqual(drop.x, -2.5);
strictEqual(drop.y, 8.25);

const touch = records[9]!;
strictEqual(touch.deviceId, 0x0020000000000001n);
strictEqual(touch.pointerId, 0xf123456789abcdefn);
strictEqual(touch.x, 25);
strictEqual(touch.y, 60);
strictEqual(touch.deltaX, -12.5);
strictEqual(touch.deltaY, 5);
strictEqual(touch.pressure, 0.625);
const release = records[10]!;
strictEqual(release.deviceId, touch.deviceId);
strictEqual(release.pointerId, touch.pointerId);
strictEqual(release.x, 50);
strictEqual(release.y, 20);
strictEqual(release.deltaX, 0);
strictEqual(release.deltaY, 0);
strictEqual(release.pressure, 0);
strictEqual(records[12]!.button, 2);
strictEqual(records[12]!.buttons, 7);
strictEqual(records[12]!.x, 12.5);
strictEqual(records[13]!.button, 0);
strictEqual(records[13]!.buttons, 6);

strictEqual(window.closed, false);
strictEqual(window.title, "salama typed events");
window.close();
strictEqual(window.closed, true);
strictEqual(window.pollEvent(), null);
lib.close();
strictEqual(text.text, "A\u00e9\u20ac\u{10348}");
strictEqual(candidates.candidates[1], "\u{10348}");
strictEqual(drop.text, "salama\r\n\u{10348}");
console.log("typed window events verified");
