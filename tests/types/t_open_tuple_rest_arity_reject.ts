// tsc-rejects: TS2555
function sum(...xs: [number, number, ...number[]]): number { return xs.length; }
console.log(sum(1));
