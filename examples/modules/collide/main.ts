import { Node as L, parse as parseL, hits as hitsL, hit as hitL } from "./left.ts";
import { Node as R, parse as parseR, hits as hitsR, hit as hitR } from "./right.ts";

console.log(new L(1).describe());
console.log(new R("one").describe());
console.log(parseL("abcd"));
console.log(parseR("abcd"));
hitL();
hitR();
hitR();
console.log(hitsL, hitsR);
