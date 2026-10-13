// `T extends { toJSON(): infer J }`: a conditional type whose pattern is an
// object type, each member matched against the member the type has and an
// `infer` bound from a property's type or a method's answer.
type Parsed<T> = T extends { toJSON(): infer J } ? J : T extends { value: infer V } ? V : T;
type FromBox<T> = T extends { get(): infer R; label?: infer L } ? [R, L] : never;

class Money {
  cents: number;
  constructor(cents: number) {
    this.cents = cents;
  }
  toJSON(): string {
    return (this.cents / 100).toFixed(2);
  }
}

function parsed<T>(value: T): Parsed<T> {
  return JSON.parse(JSON.stringify(value)) as Parsed<T>;
}

const price: Parsed<Money> = parsed(new Money(1250));
const when: Parsed<Date> = parsed(new Date(0));
const held: Parsed<{ value: number }> = 7;
const plain: Parsed<boolean> = true;
console.log(price, when, held, plain);

const box = { get: () => 42, label: "answer" };
const pair: FromBox<typeof box> = [box.get(), box.label];
console.log(pair[0] + 1, pair[1].toUpperCase());
