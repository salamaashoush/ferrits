class IndexedBase {
  value: number = 3;
  private hidden: string = "hidden";
  method(x: number): string { return String(x); }
  get label(): string { return "label"; }
  set sink(value: number) { this.value = value; }
}
class IndexedChild extends IndexedBase {}
const field: IndexedBase["value"] = 4;
const method: IndexedBase["method"] = (n: number): string => String(n + 1);
const label: IndexedBase["label"] = "getter";
const sink: IndexedBase["sink"] = 8;
const inherited: IndexedChild["method"] = method;
const hidden: IndexedBase["hidden"] = "private type";
const mixed: IndexedBase["label" | "value"] = "union";
console.log(field, method(5), label, sink, inherited(8), hidden, mixed);
export {};
