type Permissive = any & { readonly value: string };

function invoke(value: Permissive): number {
  return value(21);
}

type Empty = any & never;
type IsNever<T> = [T] extends [never] ? true : false;
const empty: IsNever<Empty> = true;

console.log(invoke((value: number) => value * 2), empty);
