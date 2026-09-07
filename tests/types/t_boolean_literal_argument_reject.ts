// tsc-rejects: TS2345
function take(value: false): boolean { return value; }
console.log(take(true));
export {};
