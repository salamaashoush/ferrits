// tsc-rejects: TS2322
type Common = ("left" | "shared") & ("right" | "shared");
const invalid: Common = "left";
console.log(invalid);
export {};
