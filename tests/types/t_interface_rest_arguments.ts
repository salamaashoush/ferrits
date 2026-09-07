interface Summer { sum(...values: number[]): number; }
class Add implements Summer {
  sum(...values: number[]): number { let result = 0; for (const value of values) result += value; return result; }
}
const summer: Summer = new Add();
console.log(summer.sum(1, 2, 3));
interface OptionalSummer { sum?(...values: number[]): number; }
const optional: OptionalSummer = new Add();
console.log(optional.sum?.(4, 5));
const fn: ((...values: number[]) => number) | undefined = (...values: number[]): number => values.length;
console.log(fn?.(1, 2, 3, 4));

const values = [6, 7, 8];
console.log(summer.sum(...values), optional.sum?.(...values), fn?.(...values));
console.log(summer.sum(), optional.sum?.(), fn?.());

interface Formatter { format(prefix: string, ...values: number[]): string; }
const formatter: Formatter = {
  format: (prefix: string, ...values: number[]): string => prefix + values.join(",")
};
console.log(formatter.format("values:", 1, ...values, 9));

interface Defaults { format(value?: number, suffix?: string): string; }
class WithDefaults implements Defaults {
  format(value: number = 42, suffix: string = "!"): string { return String(value) + suffix; }
}
const defaults: Defaults = new WithDefaults();
const pair: [number, string] = [7, "?"];
const one: [number] = [0];
console.log(defaults.format(...pair), defaults.format(...one), defaults.format());

let evaluations = 0;
function next(): number { evaluations++; return evaluations; }
function maybeFn(present: boolean): ((...values: number[]) => number) | undefined {
  return present ? (...values: number[]): number => values.length : undefined;
}
const absent = maybeFn(false);
const present = maybeFn(true);
console.log(absent?.(next(), next()), evaluations);
console.log(present?.(next(), ...values, next()), evaluations);
