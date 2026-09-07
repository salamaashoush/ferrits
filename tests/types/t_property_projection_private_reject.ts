// tsc-rejects: TS2322
class Example { private secret: number = 1; public visible: number = 2; }
const key: keyof Example = "secret";
console.log(key);
export {};
