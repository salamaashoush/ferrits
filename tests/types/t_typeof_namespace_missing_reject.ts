// tsc-rejects: TS2339
import * as path from "node:path";
type Missing = ReturnType<typeof path.salamaMissing>;
const value: Missing = 0;
console.log(value);
