function collect(...values: any[]): any[] {
  values.push("tail");
  return values;
}
const input: number[] = [1, 2];
console.log(collect.apply(undefined, input), input);
function invoke(a: number, b: string): any[] {
  return collect.apply(undefined, arguments as any);
}
console.log(invoke(3, "four"));
function prefixed(first: number, ...values: number[]): void {
  values[0] = values[0]! + 1;
  console.log(first, values);
}
const numbers: number[] = [3, 4, 5];
prefixed.apply(undefined, numbers as any);
console.log(numbers);
