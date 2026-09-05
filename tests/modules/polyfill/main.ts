// bun-diverges: bun is bun, so its own branch is the live one and it says
// so. That is the point of the test rather than a problem with it.
import { ready, runtime } from "./shim.js";

console.log(ready, runtime);
console.log("  padded  ".trimStart() + "|");
console.log("  padded  ".trimEnd() + "|");
console.log("x".padStart(3, "."));
await Promise.resolve(1).finally(() => console.log("finally"));
