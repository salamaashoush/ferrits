type Values = [number, string, boolean];
type FirstIndex = 0;
function double(value: Values[FirstIndex]): number { return value * 2; }
function upper(value: Values["1"]): string { return value.toUpperCase(); }
function selected(value: Values[0 | 2]): string {
  return typeof value === "number" ? String(value) : (value ? "yes" : "no");
}
const last: Values["2"] = true;
console.log(double(21), upper("tuple"), selected(7), selected(false), last);
function all(value: Values[number]): string { return String(value); }
console.log(all(1), all("all"), all(true));
type Optional = [number, string?];
const optional: Optional[1] = undefined;
console.log(optional);
