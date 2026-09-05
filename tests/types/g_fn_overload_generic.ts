export function tag<A extends string>(a: A): string;
export function tag<A extends string, B extends number>(a: A, b: B): string;
export function tag(a: string, b?: number): string {
  return b === undefined ? a : `${a}#${b}`;
}

console.log(tag("one"));
console.log(tag("one", 2));
