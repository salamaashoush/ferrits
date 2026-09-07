// tsc-rejects: TS2304
/// <reference path="./declaration_scope/module.d.ts" />
const invalid: ModuleRecord = { value: 7 };
console.log(invalid.value);
export {};
