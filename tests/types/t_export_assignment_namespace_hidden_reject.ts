// tsc-rejects: TS2694
/// <reference path="./ambient_modules/assignment.d.ts" />
import type * as Assigned from "assigned-types";
const invalid: Assigned.Hidden = { hidden: 7 };
console.log(invalid.hidden);
