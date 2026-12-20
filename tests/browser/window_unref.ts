import { Window } from "ferrits:window";
const window = new Window({ visible: false });
window.unref();
console.log("window unref: ok");
