// A program holding a window dies of SIGTERM, as node's does of any signal it
// has not been asked to handle. The gate checks that it died of the signal;
// the line below is only printed by a program that ran on.

import { Window } from "ferrits:window";

const window = new Window({ width: 80, height: 60, visible: false });
process.kill(process.pid, "SIGTERM");
for (let i = 0; i < 120; i++) await window.nextFrame();
console.log("a window outlived SIGTERM");
window.close();
