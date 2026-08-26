import { Vec, scaled, ORIGIN } from "./geometry.ts";
import type { Segment } from "./geometry.ts";
import label, { bump, seen } from "./counter.ts";
import * as geom from "./geometry.ts";

const a = new Vec(3, 4);
console.log(a.length());
console.log(scaled(a, 2).length());
console.log(ORIGIN.x, ORIGIN.y);

const s: Segment = { from: ORIGIN, to: a };
console.log(s.to.length());

const b = new geom.Vec(6, 8);
console.log(geom.scaled(b, 0.5).length());

console.log(label());
bump();
bump();
bump();
console.log(seen);
