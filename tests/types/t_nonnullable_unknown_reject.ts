// tsc-rejects: TS2322
const invalid: NonNullable<unknown> = undefined;
console.log(invalid);
export {};
