function parse(s: string): number | string {
  const n = Number(s);
  return Number.isNaN(n) ? s : n;
}
const a = parse("12");
console.log(typeof a === "number" ? a + 1 : a.length);
