function signedReturn(value: number): number {
  return value | 0;
}

function unsignedReturn(value: number): number {
  return value >>> 0;
}

function mixedReturn(flag: boolean, value: number): number {
  if (flag) return value | 0;
  return value >>> 0;
}

function mutableReturn(flag: boolean, value: number): number {
  let result = value | 0;
  if (flag) result = 4294967296;
  return result;
}

function capturedReturn(flag: boolean): number {
  let result = 3;
  function change(): void { result = 4294967295; }
  if (flag) change();
  return result;
}

function unknownReturn(value: number): number {
  return value;
}

function fractionalReturn(value: number): number {
  return value + 0.25;
}

function exceptionalReturn(flag: boolean): number {
  if (flag) return -0;
  return Number.NaN;
}

const operations: Array<(value: number) => number> = [signedReturn, unsignedReturn];
const branches: Array<(flag: boolean, value: number) => number> = [mixedReturn, mutableReturn];
const captures: Array<(flag: boolean) => number> = [capturedReturn, exceptionalReturn];
const identities: Array<(value: number) => number> = [unknownReturn];
const fractions: Array<(value: number) => number> = [fractionalReturn];
for (const value of [-4294967297, -2147483649, -2147483648, -1, -0, 0, 0.25,
  2147483647, 2147483648, 4294967295, 4294967296, NaN, Infinity, -Infinity]) {
  console.log(signedReturn(value), unsignedReturn(value));
  console.log(mixedReturn(false, value), mixedReturn(true, value));
  console.log(mutableReturn(false, value), mutableReturn(true, value));
  for (const operation of operations) console.log(operation(value));
  for (const branch of branches) console.log(branch(false, value), branch(true, value));
}
for (const capture of captures) console.log(capture(false), Object.is(capture(true), -0));
for (const identity of identities) console.log(identity(0), identity(9007199254740991));
for (const fraction of fractions) console.log(fraction(-1), fraction(1));
console.log(capturedReturn(false), capturedReturn(true));
console.log(unknownReturn(0), unknownReturn(9007199254740991));
console.log(fractionalReturn(-1), fractionalReturn(1));
console.log(Object.is(exceptionalReturn(true), -0), Number.isNaN(exceptionalReturn(false)));
