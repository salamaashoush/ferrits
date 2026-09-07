declare namespace Types { export type Wrap<T> = { top: T }; }
declare namespace Outer {
  export namespace Types { export type Wrap<T> = { value: T }; }
  export namespace Inner {
    export interface Holder<Types> { data: Types.Wrap<Types>; }
  }
}
const value: Outer.Inner.Holder<number> = { data: { value: 42 } };
console.log(value.data.value);

type Item = number;
declare namespace Scope {
  type Item = string;
  namespace Nested {
    interface Container { item: Item; }
  }
}
const text: Scope.Nested.Container = { item: "nearest" };
console.log(text.item);

declare namespace Deep.Middle {
  namespace Types { type Wrap<T> = { inside: T }; }
  namespace Leaf { interface Container<Types> { item: Types.Wrap<Types>; } }
}
const deep: Deep.Middle.Leaf.Container<string> = { item: { inside: "nested" } };
console.log(deep.item.inside);
