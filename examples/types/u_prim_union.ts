function show(v: string | number | boolean): string {
  if (typeof v === "string") return `s:${v}`;
  if (typeof v === "number") return `n:${v}`;
  return `b:${v}`;
}
console.log(show("a"), show(1), show(true));
