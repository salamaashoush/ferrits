interface Wide {
  (): number;
  extra: string;
  label: string;
}
interface Narrow {
  (): number;
  label: string;
  optional?: string;
}
function view(value: Wide): Narrow { return value; }
interface Optional { (): number; label?: string; }
const optional: Optional = (): number => 7;
console.log(optional());
console.log("callable property view checks");
