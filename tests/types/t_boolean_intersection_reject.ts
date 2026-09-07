// tsc-rejects: TS2322
type Impossible = true & false;
const invalid: Impossible = true;
console.log(invalid);
export {};
