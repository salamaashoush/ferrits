// tsc-rejects: TS2448
function make<T>(value: T) { return value; }
console.log(alias(1));
const alias = make;
