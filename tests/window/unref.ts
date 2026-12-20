import { Window } from "ferrits:window";

const window = new Window({ visible: false });
window.unref();
console.log("unreferenced window does not hold the loop");
