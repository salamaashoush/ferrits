// tsc-rejects: TS2305
/// <reference path="./ambient_modules/assignment.d.ts" />
import type { Hidden } from "assigned-types";
const hidden: Hidden = { hidden: 1 };
console.log(hidden.hidden);
