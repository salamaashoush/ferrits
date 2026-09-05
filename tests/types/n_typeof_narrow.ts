function f(v: string | number | boolean): string {
  if (typeof v === "string") return v;
  if (typeof v === "number") return `${v}`;
  return v ? "t" : "f";
}
console.log(f("a"), f(1), f(true));
