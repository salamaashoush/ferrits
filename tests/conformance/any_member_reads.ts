// A property read off a value `tsc` types `any`, which `JSON.parse` answers,
// is the property the value holds at run time: a record's entry, the
// `length` of an array or a string, and `undefined` for anything else.
const text = (value: unknown) => (typeof value === "string" ? value : undefined);
function manifest(source: string): { name?: string; version?: string; count: number } {
  const json = JSON.parse(source);
  return { name: text(json?.name), version: text(json?.version), count: Number(json?.list?.length ?? -1) };
}
console.log(manifest('{"name":"upm","version":"1.0.0","list":[1,2,3]}'));
console.log(manifest('{"name":5}'), manifest("[1,2]"), manifest('"word"'), manifest("null"));
try {
  const broken = JSON.parse("null");
  console.log(broken.name);
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
