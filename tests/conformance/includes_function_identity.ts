// `includes`, `indexOf` and `lastIndexOf` over functions compare what `===`
// does, which is the function and not the adapter a cast to another
// signature wrapped it in.
type Fn = (...args: any[]) => void;
const first = (n: number, s: string): void => {
  console.log(n, s);
};
const other = (): void => {};
const wide: Fn[] = [other as Fn, first as Fn, first as Fn];
const back = wide.map((f) => f as (n: number, s: string) => void);
console.log(wide.includes(first as Fn), back.includes(first), back.includes(other as (n: number, s: string) => void));
console.log(wide.indexOf(first as Fn), wide.lastIndexOf(first as Fn), back.indexOf(first));
back[1]!(1, "a");
