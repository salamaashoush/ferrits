import Box from "./box.ts";
import Plain from "./plain.ts";
import d, { x, bump } from "./live.ts";

const b = new Box<number>(1);
const p = new Plain();
console.log(b.v, b instanceof Box, Box.made, p.n, p instanceof Plain);
bump();
console.log(d, x);
