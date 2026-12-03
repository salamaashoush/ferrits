import { Child, extractChannel, buildAttachment, cloneStyle } from "./lib.mjs";

const c1 = new Child("custom");
const c2 = new Child();
console.log("ctor:" + c1.tag + "," + c1.extra + "|" + c2.tag + "," + c2.extra);
console.log("num:" + extractChannel(0x123456) + "," + extractChannel("no"));
const a1 = buildAttachment("tex0", true);
const a2 = buildAttachment("tex1", false);
console.log("att:" + a1.view + "," + a1.loadOp + "," + a1.clearValue + "|" + a2.view + "," + a2.loadOp + "," + a2.clearValue);
const s = cloneStyle({ color: 255, alpha: 0.5 });
console.log("style:" + s.color + "," + s.alpha);
