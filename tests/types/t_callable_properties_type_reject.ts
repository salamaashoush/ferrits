// tsc-rejects: TS2322
interface Callable<T> { (value: number): number; label: T; }
function convert(value: Callable<number>): Callable<string> {
  return value;
}
