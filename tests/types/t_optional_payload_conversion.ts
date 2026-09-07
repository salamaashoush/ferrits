type NumberFn = () => number;
type UnknownFn = () => unknown;
function makeFunction(mode: number): NumberFn | null | undefined {
  if (mode === 0) return null;
  if (mode === 1) return undefined;
  return (): number => 42;
}
function convertFunction(mode: number): void {
  const source = makeFunction(mode);
  const target: UnknownFn | null | undefined = source;
  const fixed: UnknownFn | null | undefined = (): number => 17;
  console.log(target === source, target === null, target === undefined, target?.(), fixed?.());
}
interface Reader { read(): unknown; }
class Value { read(): number { return 29; } }
function makeValue(mode: number): Value | null | undefined {
  if (mode === 0) return null;
  if (mode === 1) return undefined;
  return new Value();
}
function convertView(mode: number): void {
  const source = makeValue(mode);
  const target: Reader | null | undefined = source;
  console.log(target === source, target === null, target === undefined, target?.read());
}
function makeNumber(mode: number): number | null | undefined {
  if (mode === 0) return null;
  if (mode === 1) return undefined;
  return 7;
}
function convertNumber(mode: number): void {
  const source = makeNumber(mode);
  const tagged: unknown = source;
  const union: number | string | null | undefined = source;
  console.log(tagged === null, tagged === undefined, tagged, union);
}
function makeBoolean(mode: number): boolean | null | undefined {
  if (mode === 0) return null;
  if (mode === 1) return undefined;
  return false;
}
function convertBoolean(mode: number): void {
  const source = makeBoolean(mode);
  const tagged: unknown = source;
  const union: boolean | string | null | undefined = source;
  console.log(tagged === null, tagged === undefined, tagged, union);
}
for (let mode = 0; mode < 3; mode++) {
  convertFunction(mode);
  convertView(mode);
  convertNumber(mode);
  convertBoolean(mode);
}

type CallableReader = NumberFn & { read: () => number };
function makeCallable(mode: number): CallableReader | null | undefined {
  if (mode === 0) return null;
  if (mode === 1) return undefined;
  return Object.assign((): number => 1, { read: (): number => 53 });
}
for (let mode = 0; mode < 3; mode++) {
  const source = makeCallable(mode);
  const target: Reader | null | undefined = source;
  console.log(target === source, target === null, target === undefined, target?.read());
}
