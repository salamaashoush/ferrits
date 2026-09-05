interface Shown {
  show(): string;
}

interface Named<A> extends Shown {
  readonly name: string;
  readonly held: A;
}

const one: Named<number> = {
  name: "one",
  held: 1,
  show: () => "one=1",
};

console.log(one.name, one.held, one.show());
