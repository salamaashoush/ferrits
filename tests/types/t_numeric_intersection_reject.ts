// tsc-rejects: TS2322
type Common = (1 | 2 | 3) & (2 | 3 | 4);
const invalid: Common = 1;
console.log(invalid);
export {};
