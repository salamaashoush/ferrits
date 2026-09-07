/// <reference path="./declaration_scope/global.d.ts" />
import type { ModuleRecord } from "./declaration_scope/module.js";
const local: ModuleRecord = { value: 7 };
const global: GlobalRecord = { label: "global" };
console.log(local.value, global.label);
