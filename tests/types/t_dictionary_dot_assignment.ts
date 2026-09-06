// Dot and bracket writes share table storage and preserve evaluation order.
const values: Record<string, number> = {};
let order = "";
function receiver(): Record<string, number> {
  order += "receiver ";
  return values;
}
function rhs(): number {
  order += "rhs ";
  values.count = 100;
  return 3;
}
console.log(receiver().count = 2);
console.log(receiver().count! += rhs());
console.log(values["count"], order);
const labels: Record<string, string> = {};
labels.name = "first";
labels.name! += " second";
console.log(labels["name"]);
