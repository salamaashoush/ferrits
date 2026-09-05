interface Chain {
  tag<A extends Chain>(this: A): string;
  step<A extends string>(a: A): string;
  step<A extends string, B extends number>(a: A, b: B): string;
}

interface Boxed extends Chain {
  readonly held: string;
}

const box: Boxed = {
  held: "start",
  tag: () => "chained",
  step: (a: string, b?: number) => (b === undefined ? a : `${a}#${b}`),
};

console.log(box.held);
console.log(box.tag());
console.log(box.step("one"));
console.log(box.step("one", 2));
