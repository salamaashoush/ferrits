// tsc-rejects: TS2322
import * as path from "node:path";
const segments: Parameters<typeof path.join> = [42];
console.log(segments.length);
