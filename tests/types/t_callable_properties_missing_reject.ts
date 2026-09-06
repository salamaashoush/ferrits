// tsc-rejects: TS2741
interface Callable {
  (value: number): number;
  label: string;
}
const plain = (value: number): number => value + 1;
const callable: Callable = plain;
console.log(callable(1));
