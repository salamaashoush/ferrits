// tsc-rejects: TS2459
/// <reference path="./ambient_modules/types.d.ts" />
import type { Entry } from "ambient-facade";
const invalid: Entry = { value: 7 };
console.log(invalid.value);
