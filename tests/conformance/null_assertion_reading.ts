// Reading through a `!` whose value is absent throws node's `TypeError`
// for the read, naming the property: `Cannot read properties of undefined
// (reading 'name')`. A computed key is evaluated before the throw, once. A
// payload that is not a pointer is tested too: a number came back `NaN` and
// `find(...)!` answered the last element it had looked at.
const tableA: { [k: string]: { name: string } } = { a: { name: "A" } };
const listA: string[] = [];
for (const f of [
  () => tableA["missing"]!.name,
  () => listA[3]!.length,
  () => tableA["missing"]!["name"],
  () => { const k = "name"; return tableA["missing"]![k as "name"]; },
  () => listA[0]!.toUpperCase(),
]) {
  try { console.log(f()); } catch (e) { console.log((e as Error).name, (e as Error).message); }
}
const n = null as { x: number } | null;
try { console.log(n!.x); } catch (e) { console.log((e as Error).name, (e as Error).message); }
const nums: number[] = [];
const table: { [k: string]: { name: string } } = {};
let calls = 0;
function key(): "name" { calls++; return "name"; }
for (const f of [
  () => nums[4]!.toFixed(1),
  () => table["zz"]![key()],
  () => (table["zz"]!).name,
  () => table["zz"]!.name.length,
  () => [1, 2].find((x) => x > 5)!.toString(),
  () => new Map<string, { v: number }>().get("k")!.v,
]) {
  try { console.log(f()); } catch (e) { console.log((e as Error).name, (e as Error).message); }
}
console.log("key calls", calls);
export {};
