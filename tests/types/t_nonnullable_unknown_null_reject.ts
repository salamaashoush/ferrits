// tsc-rejects: TS2322
const invalid: NonNullable<unknown> = null;
console.log(invalid);
export {};
