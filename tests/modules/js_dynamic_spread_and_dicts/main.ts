import {
  runMath,
  cacheSet,
  cacheClear,
  cacheGet,
  extractDesc,
  Dispatcher,
} from "./helpers.js";

console.log("math:", runMath(10, 3));

cacheSet("k1", "val1");
cacheSet("k2", "val2");
cacheClear("k1");
console.log("cache:", cacheGet("k1"), cacheGet("k2"), cacheGet("k3"));

console.log("d1:", extractDesc({ groups: "G1" }));
console.log("d2:", extractDesc({ flags: 2, resources: "R1" }));

const d = new Dispatcher();
d.run("add", [1, 2]);
d.run("add", [1, 2, 3]);
d.run("join", ["nums", 7, 8, 9]);
console.log("dispatch:", d.log.join(" | "));
