// tsc-rejects: TS2322
const invalid: NonNullable<null> = null;
console.log(invalid);
export {};
