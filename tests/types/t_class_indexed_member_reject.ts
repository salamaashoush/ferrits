// tsc-rejects: TS2322
class Indexed {
  method(value: number): string { return String(value); }
}
const wrong: Indexed["method"] = (value: string): string => value;
console.log(wrong);
export {};
