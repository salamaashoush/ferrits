// tsc-rejects: TS2556
function sum(...xs: [number, number, ...number[]]): number { return xs.length; }
const xs: number[] = [1, 2];
console.log(sum(...xs));
