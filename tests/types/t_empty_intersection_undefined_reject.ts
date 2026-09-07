// tsc-rejects: TS2322
type Present = (string | undefined) & {};
const invalid: Present = undefined;
console.log(invalid);
export {};
