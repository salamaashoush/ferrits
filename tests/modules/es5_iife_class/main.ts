import { Vec2 } from "./vec.js";

const a = new Vec2(3, 4);
const b = a.scale(5);
console.log("vec:", a.x, a.y, a.sum(), b.x, b.y, b.sum(), a instanceof Vec2);
