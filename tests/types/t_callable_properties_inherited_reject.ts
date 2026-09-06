// tsc-rejects: TS2741
interface Named { label: string; }
interface Callable extends Named { (value: number): number; }
const callable: Callable = (value: number): number => value;
console.log(callable(1));
