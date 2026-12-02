import { sumPairs, makeList } from "./geom.js";

const res = sumPairs([1, 2, 3, 4, 5, 6], 10);
console.log("sumPairs:", res.join(","));

const f32 = new Float32Array([2, 3, 4, 5]);
console.log("f32:", sumPairs(f32).join(","));

const head = makeList(7, 8);
console.log("list:", head.x, head.y, head.next?.x, head.next?.y);
