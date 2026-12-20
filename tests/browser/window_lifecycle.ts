import { window as win, input } from "@ferrits/raylib";
import { document, HTMLCanvasElement, KeyboardEvent } from "ferrits:dom";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

const canvas = HTMLCanvasElement.from(document.getElementById("ferrits")!);
for (let i = 0; i < 3; i++) {
  win.open(160, 100, "lifecycle");
  canvas.dispatchEvent(new KeyboardEvent("keydown", { key: "s", code: "KeyS" }));
  check(input.typed === "s", "each open must install exactly one input listener");
  canvas.dispatchEvent(new KeyboardEvent("keyup", { key: "s", code: "KeyS" }));
  win.close();
  check(document.getElementById("ferrits") !== null, "closing must preserve the embedding canvas");
  canvas.dispatchEvent(new KeyboardEvent("keydown", { key: "s", code: "KeyS" }));
  check(input.typed === "", "a closed renderer must not receive input");
}
console.log("window lifecycle: ok");
