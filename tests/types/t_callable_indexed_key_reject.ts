// tsc-rejects: TS2322
interface Callable {
  (value: number): number;
  label: string;
}
const key: keyof Callable = "missing";
console.log(key);
