// tsc-rejects: TS2322
type Impossible = number & string;
const invalid: Impossible = 1;
console.log(invalid);
export {};
