import { Window } from "tsllvm:window";
const window = new Window({ visible: false });
window.unref();
console.log("window unref: ok");
