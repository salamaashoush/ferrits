// tsc-rejects: TS2554
class Optional { run(n: number = 7): number { return n; } }
class Required { run(n: number): number { return n; } }
function run(value: Optional | Required): number { return value.run(); }
console.log(run(new Required()));
export {};
