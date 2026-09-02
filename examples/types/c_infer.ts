type Elem<T> = T extends (infer U)[] ? U : T;
const a: Elem<number[]> = 1;
const b: Elem<string> = "s";
console.log(a, b);
