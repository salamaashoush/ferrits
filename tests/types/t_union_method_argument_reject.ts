// tsc-rejects: TS2345
class A { run(value: number): number { return value; } }
class B { run(value: number): string { return String(value); } }
function run(value: A | B): void { console.log(value.run("wrong")); }
run(new A());
export {};
