interface Fmt {
  show<A extends string>(a: A): string;
}

interface Apply {
  <A extends string>(a: A): string;
}

type Join = <A extends number>(items: ReadonlyArray<A>) => string;

const fmt: Fmt = { show: (a: string) => a.toUpperCase() };
const apply: Apply = (a: string) => `[${a}]`;
const join: Join = (items: ReadonlyArray<number>) => items.join("-");

console.log(fmt.show("kept"));
console.log(apply("wrapped"));
console.log(join([7, 8, 9]));
