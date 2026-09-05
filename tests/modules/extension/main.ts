import { version } from "./shim.js";

console.log(version, shimLoaded);
console.log([4, 5, 6].first());
console.log(["a"].first(), ([] as number[]).first());
