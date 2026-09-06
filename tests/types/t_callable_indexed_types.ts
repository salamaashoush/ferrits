interface Named { label: string; }
interface Callable<T> extends Named {
  (value: number): T;
  count: number;
}
type Label = Callable<boolean>["label"];
type Count = Callable<boolean>["count"];
type Keys = keyof Callable<boolean>;
const label: Label = "callable";
const count: Count = 3;
const first: Keys = "label";
const second: Keys = "count";
console.log(label, count, first, second);

interface Constructor<T> extends Named {
  new (value: T): { value: T };
  version: number;
}
const version: Constructor<string>["version"] = 2;
const constructorLabel: Constructor<string>["label"] = "constructor";
const constructorKey: keyof Constructor<string> = "version";
console.log(constructorLabel, version, constructorKey);
