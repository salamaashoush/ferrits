import { strictEqual } from "node:assert";
import { dlopen } from "node:ffi";
import { Window, type WindowEvent } from "ferrits:window";

const { lib, functions } = dlopen(process.env.FERRITS_WINDOW_TEST_LIBRARY!, {
  window_test_arm: { arguments: ["pointer"], return: "int32" },
  window_test_watch_resize: { arguments: ["pointer"], return: "int32" },
});

let prematureCalls = 0;
const premature = lib.registerCallback({ arguments: [], return: "void" }, (): void => {
  prematureCalls++;
});
strictEqual(functions.window_test_arm(premature), 0);
strictEqual(functions.window_test_watch_resize(premature), 0);
strictEqual(prematureCalls, 0);
lib.unregisterCallback(premature);

function openWindow(): Window {
  const window = new Window({ width: 100, height: 80, visible: false, title: "salama reentrant" });
  while (window.pollEvent() !== null) {}
  return window;
}

const first = openWindow();
let firstCalls = 0;
const closeDuringPoll = lib.registerCallback({ arguments: [], return: "void" }, (): void => {
  firstCalls++;
  first.close();
});
strictEqual(functions.window_test_arm(closeDuringPoll), 1);
strictEqual(firstCalls, 0);
strictEqual(first.pollEvent(), null);
strictEqual(firstCalls, 1);
strictEqual(first.closed, true);
strictEqual(first.pollEvent(), null);
lib.unregisterCallback(closeDuringPoll);

const second = openWindow();
const waiting: { promise: Promise<WindowEvent | null> | null } = { promise: null };
let secondCalls = 0;
const readDuringPoll = lib.registerCallback({ arguments: [], return: "void" }, (): void => {
  secondCalls++;
  waiting.promise = second.nextEvent();
  second.resize(112, 96);
});
strictEqual(functions.window_test_arm(readDuringPoll), 1);
strictEqual(secondCalls, 0);
let overtakingError = "";
try {
  second.pollEvent();
} catch (error) {
  overtakingError = error instanceof Error ? error.message : "non-Error rejection";
}
strictEqual(secondCalls, 1);
strictEqual(overtakingError, "pollEvent cannot overtake pending nextEvent reads");
const pending = waiting.promise;
if (pending === null) throw new Error("the reentrant read was not registered");
const resized = await pending;
if (resized === null) throw new Error("the resize event was lost");
strictEqual(resized.type, "resized");
strictEqual(resized.windowId, second.id);
strictEqual(resized.width, 112);
strictEqual(resized.height, 96);
strictEqual(second.closed, false);
second.close();
strictEqual(second.closed, true);
lib.unregisterCallback(readDuringPoll);

const third = openWindow();
let resizeCalls = 0;
const closeDuringResize = lib.registerCallback({ arguments: [], return: "void" }, (): void => {
  resizeCalls++;
  third.close();
});
strictEqual(functions.window_test_watch_resize(closeDuringResize), 1);
strictEqual(resizeCalls, 0);
third.resize(120, 90);
strictEqual(resizeCalls, 1);
strictEqual(third.closed, true);
strictEqual(third.pollEvent(), null);
third.close();
strictEqual(resizeCalls, 1);
lib.unregisterCallback(closeDuringResize);
lib.close();
console.log("reentrant window lifetime verified");
