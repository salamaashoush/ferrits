// The Gamepad API on whatever pads this machine has, which may be none: what
// is checked is what holds for any number of them. Four indices, each a pad
// or `null`; a pad at its own index, standard, with the standard's four axes
// in range and at least its seventeen buttons.

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

const pads = navigator.getGamepads();
check(pads.length === 4, "four indices, as Chrome answers");
for (let i = 0; i < pads.length; i++) {
  const pad = pads[i];
  if (pad === null || pad === undefined) continue;
  check(pad.index === i, "a pad is at its own index");
  check(pad.connected && pad.mapping === "standard", "connected and standard");
  check(pad.axes.length === 4 && pad.axes.every((a) => a >= -1 && a <= 1), "four axes in range");
  check(pad.buttons.length >= 17, "the standard's buttons");
  check(pad.buttons.every((b) => b.value >= 0 && b.value <= 1 && (!b.pressed || b.touched)),
    "a pressed button is touched");
  check(pad.id.includes("STANDARD GAMEPAD"), "Chrome's id: " + pad.id);
}
// The same objects a second time, brought up to date rather than made again.
const again = navigator.getGamepads();
for (let i = 0; i < 4; i++) {
  const first = pads[i];
  if (first !== null && first !== undefined) check(again[i] === first, "one object a pad");
}
const event = new GamepadEvent("gamepadconnected", { gamepad: pads[0] ?? (null as unknown as Gamepad) });
check(event.type === "gamepadconnected" && event instanceof Event, "a GamepadEvent is an Event");
console.log("gamepads: ok");
