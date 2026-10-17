// Overloads that return a non-empty tuple, `[A, ...A[]]`, held as one closure
// whose widest result joins a function and that tuple: the shape of Effect's
// `Array.makeBy` over `dual`. The tuple is the array it wraps with a minimum
// length, so a union holding it holds the array's pointer.
export const dual: {
  <DataLast extends (...args: Array<any>) => any, DataFirst extends (...args: Array<any>) => any>(
    arity: Parameters<DataFirst>["length"],
    body: DataFirst
  ): DataLast & DataFirst
  <DataLast extends (...args: Array<any>) => any, DataFirst extends (...args: Array<any>) => any>(
    isDataFirst: (args: IArguments) => boolean,
    body: DataFirst
  ): DataLast & DataFirst
} = function(arity: any, body: any) {
  return body;
} as any;
const makeBy: {
  <A>(f: (i: number) => A): (n: number) => [A, ...A[]];
  <A>(n: number, f: (i: number) => A): [A, ...A[]];
} = dual(2, <A>(n: number, f: (i: number) => A) => {
  const out: A[] = [];
  for (let i = 0; i < n; i++) out.push(f(i));
  return out as [A, ...A[]];
});
console.log(makeBy(3, (i) => i * 2));

export {};
