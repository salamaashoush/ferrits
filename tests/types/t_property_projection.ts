interface Callable { (value: number): number; label: string; enabled?: boolean; }
const empty: Pick<Callable, never> = {};
const label: Pick<Callable, "label"> = { label: "pick" };
const omitted: Omit<Callable, never> = { label: "omit" };
type EmptyKeys = Exclude<"a" | "b", "a" | "b">;
const mapped: { [K in EmptyKeys]: number } = {};
const ordinary: Omit<{ value: number }, never> = { value: 7 };
class Source {
  value: number = 1;
  method(x: number): string { return String(x); }
  get label(): string { return "source"; }
}
const fields: Pick<Source, "value" | "label"> = { value: 3, label: "class" };
const method: Pick<Source, "method"> = { method: (x: number): string => String(x + 1) };
const key: keyof Source = "method";
console.log(JSON.stringify(empty), label.label, omitted.label, JSON.stringify(mapped), ordinary.value);
console.log(fields.value, fields.label, method.method(8), key);
export {};
