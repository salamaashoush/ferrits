import { Window } from "ferrits:window";
import { Event, EventTarget } from "ferrits:dom";

const window = new Window({ width: 99, height: 79, highDpi: false });
const target = new EventTarget();
let changes = 0;
const listener = target.addEventListener("resize", () => {
  const retained = ["Salama".repeat(128)];
  window.resize(100 + changes, 80 + changes);
  const date = new Date(Date.UTC(2026, 8, 20)).toISOString();
  if (date !== "2026-09-20T00:00:00.000Z" || retained[0]?.length !== 768)
    throw new Error("nested window import corrupted live state");
  changes++;
});
const timer = setInterval(() => target.dispatchEvent(new Event("resize")), 5);
const result = await Promise.any([new Promise<number>(resolve => setTimeout(() => resolve(42), 100))]);
clearInterval(timer);
target.removeEventListener("resize", listener);
if (result !== 42 || changes === 0 || window.width !== 99 + changes)
  throw new Error("window readiness lost a suspended activation");
window.close();
console.log("window jspi: ok");
