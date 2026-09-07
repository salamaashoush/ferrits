// tsc-rejects: TS2345
class A {
 run(value: "a"): string;
 run(value: string): string { return value; }
}
class B {
 run(value: "a"): string;
 run(value: string): string { return value; }
}
function run(value: A | B): string { return value.run("b"); }
console.log(run(new A()));
export {};
