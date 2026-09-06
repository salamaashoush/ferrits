const turns = Number(process.argv[2] ?? "1000");
interface View { (value: number, ...rest: number[]): number; label: string; invoke: (value: number, ...rest: number[]) => number; }
function make(index: number) {
  const functionValue = (value: number): number => index + value;
  return Object.assign(functionValue, {
    label: "function-" + index,
    invoke: (value: number, extra: number = 1): number => index - value - extra
  });
}
function named(value: number): number { return value; }
let total = 0;
for (let index = 0; index < turns; index++) {
  const value = make(index);
  const view: View = value;
  total += view(1, 2) + view.invoke(1, 2);
  view.label = "updated-" + index;
  total += value.label.length;
  const shared = Object.assign(named, { label: "static-" + index });
  total += shared.label.length;
}
console.log(total);
