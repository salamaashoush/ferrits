// tsc-rejects: TS2322
class A { run(): void {} }
class B { run(): void {} }
function run(value: A | B): undefined { return value.run(); }
console.log(run(new A()));
export {};
