// tsc-rejects: TS2322
const invalid: NonNullable<undefined> = undefined;
console.log(invalid);
export {};
