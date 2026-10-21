// A method whose overloads have type parameters runs its implementation,
// and answers what the overload the call matched says.
class Params {
  values: Record<string, string> = { name: "salama" };
  param<K extends "name">(key: K): string;
  param(key: string): string | undefined;
  param<T extends string = "all">(): Record<string, string>;
  param(key?: string): unknown {
    return key ? this.values[key] : this.values;
  }
}

const p = new Params();
const name: string = p.param("name");
console.log(name.toUpperCase());
console.log(p.param("missing"));
console.log(p.param());
export {};
