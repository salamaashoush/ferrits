// tsc-rejects: TS2322
/// <reference path="./ambient_modules/types.d.ts" />
import type { Entry } from "ambient-numbers";
const invalid: Entry = { value: "wrong" };
console.log(invalid.value);
