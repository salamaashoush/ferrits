// tsc-rejects: TS2322
/// <reference path="./ambient_modules/builtin.d.ts" />
import type { PathLabel } from "node:path";
const invalid: PathLabel = { label: 7 };
console.log(invalid.label);
