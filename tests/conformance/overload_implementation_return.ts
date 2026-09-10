export {};

function choose(value: string): string;
function choose(value: number): number;
function choose(value: unknown): unknown {
  if (typeof value === "string") return value;
  if (typeof value === "number") return value;
  return;
}
console.log(choose("value").toUpperCase(), choose(42) + 1);

function compose(first: (value: number) => number): (value: number) => number;
function compose(first: (value: number) => number, second: (value: number) => number): (value: number) => number;
function compose(first: (value: number) => number, second?: (value: number) => number): unknown {
  if (arguments.length === 1) return first;
  if (second !== undefined) return (value: number) => second(first(value));
  return;
}
console.log(compose(value => value + 1)(4));
console.log(compose(value => value + 1, value => value * 2)(4));

function asText(value: number): string;
function asText(value: string): string;
function asText(value: number | string): string | undefined {
  return String(value);
}
console.log(asText(7).length, asText("eight").length);

function asyncChoose(value: string): Promise<string>;
function asyncChoose(value: number): Promise<number>;
async function asyncChoose(value: unknown): Promise<unknown> {
  await Promise.resolve(0);
  return value;
}
console.log(await asyncChoose("async"), await asyncChoose(9));
