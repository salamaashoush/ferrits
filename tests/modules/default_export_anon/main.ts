import addTen from "./fn_a.ts";
import shout from "./fn_b.ts";
import Box from "./cls.ts";

console.log(addTen(5), addTen.name);
console.log(shout("ok"), shout.name);
const b = new Box(7);
console.log(b.value, b.double(), b instanceof Box);
