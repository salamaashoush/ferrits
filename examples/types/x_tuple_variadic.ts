// tsllvm-refuses: unsupported tuple element
type Push<T extends unknown[], V> = [...T, V];
const p: Push<[number], string> = [1, "s"];
console.log(p[0], p[1]);
