import { Window } from "ferrits:window";

const window = new Window({ width: 80, height: 60, visible: false });
window.unref();
void window.nextFrame().then(() => { throw new Error("unreferenced frame kept the loop alive"); });
console.log("unreferenced window frame does not hold the loop");
