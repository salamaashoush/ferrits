type Labelled = ((n: number) => number) & { label: string };
const labelled: Labelled = Object.assign((n: number): number => n + 1, { label: "named" });
console.log(labelled(3), labelled.label);

interface Left { (n: number): number; label: string; }
interface Right { (n: number): number; unit: string; }
const both: Left & Right = Object.assign((n: number): number => n * 2, { label: "both", unit: "px" });
console.log(both(6), both.label, both.unit);

class Box { value: number = 9; }
type Constructor = (new() => Box) & { label: string };
const constructor: Constructor = Object.assign(Box, { label: "box" });
console.log(new constructor().value, constructor.label);
class Choice {
  value: string;
  constructor(value: number | string) { this.value = String(value); }
}
type Factory = (new(value: number) => Choice) & (new(value: string) => Choice) & { label: string };
const factory: Factory = Object.assign(Choice, { label: "choice" });
console.log(new factory(4).value, new factory("hi").value, factory.label);
