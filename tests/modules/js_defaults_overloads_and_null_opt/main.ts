import { CacheBox, clampJs, runColordStyle } from "./lib.mjs";

const box = new CacheBox("hello");
box.put("a", 123);
box.put("b", "xyz");
const before = box.hasLabel();
box.destroy();
const after = box.hasLabel();
console.log("cache:" + box.get("a") + "," + box.get("b") + "," + before + "," + after);
console.log("clamp:" + clampJs(0.5) + "," + clampJs(-2, 0) + "," + clampJs(5, 0, 3));
console.log("colord:" + runColordStyle());
