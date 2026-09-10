interface Derived extends Base {
  convert: (input: this["input"]) => this["output"];
}

interface Base {
  input: number;
  output: string;
}

const value: Derived = {
  input: 4,
  output: "value",
  convert: n => "result-" + n
};
console.log(value.convert(value.input));

interface GenericDerived extends GenericBase<number> {
  convert: (input: this["input"]) => string;
}

interface GenericBase<T> {
  input: T;
}

const generic: GenericDerived = { input: 8, convert: n => "generic-" + n };
console.log(generic.convert(generic.input));
