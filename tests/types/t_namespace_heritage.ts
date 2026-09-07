declare namespace Scope {
  interface Parent<T> { value: T; }
  interface Child<T> extends Parent<T> { name: string; }
  namespace Nested { interface Leaf extends Parent<number> { } }
}
const child: Scope.Child<string> = { value: "inherited", name: "child" };
const leaf: Scope.Nested.Leaf = { value: 42 };
console.log(child.value, child.name, leaf.value);

declare namespace Ordered {
  interface Child extends Ordered.Parent { name: string; }
  interface Parent extends Grand { }
  interface Grand { value: number; }
}
const ordered: Ordered.Child = { name: "ordered", value: 9 };
console.log(ordered.name, ordered.value);

declare namespace Defaults {
  interface Parent<T = string> { value: T; }
  interface Child extends Parent { }
  type Alias<T> = { item: T };
  interface FromAlias<T> extends Alias<T> { }
}
const defaulted: Defaults.Child = { value: "default" };
const alias: Defaults.FromAlias<number> = { item: 17 };
console.log(defaulted.value, alias.item);
