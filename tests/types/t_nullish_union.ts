function show(value: null | undefined): void {
  const wider: number | null | undefined = value;
  const unknown: unknown = value;
  console.log(value, typeof value, value === null, value === undefined, value ?? "fallback", Boolean(value));
  console.log(wider, unknown, String(value), JSON.stringify([value]));
}
show(null);
show(undefined);
function asserted(value: null | undefined): void {
  const narrow = value as null;
  console.log(narrow, String(narrow), typeof narrow, narrow ?? "fallback", Boolean(narrow));
}
asserted(undefined);
asserted(null);
function containers(value: null | undefined): void {
  const list: (null | undefined)[] = [value];
  console.log(list, JSON.stringify(list));
  const asserted: null[] = [value as null];
  console.log(asserted, JSON.stringify(asserted));
}
containers(null);
containers(undefined);
function object(value: null | undefined): void {
  console.log(JSON.stringify({ value }), JSON.stringify({ narrow: value as null }));
}
object(null);
object(undefined);
function documents(value: number | null | undefined): void {
  console.log(JSON.stringify(value), JSON.stringify({ before: 1, value, after: 2 }));
}
documents(3);
documents(null);
documents(undefined);
console.log(JSON.stringify(undefined), JSON.stringify(null));

export {};
