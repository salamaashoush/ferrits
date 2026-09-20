function cancellation(count: number): number {
  let sum = 0;
  for (let i = 0; i < count; i++) {
    const lane = i % 4;
    const value = lane === 0 ? 9007199254740992 : lane === 1 ? 1 : lane === 2 ? -9007199254740992 : -1;
    sum += value;
  }
  return sum;
}

function repeated(initial: number, value: number, count: number): number {
  let sum = initial;
  for (let i = 0; i < count; i++) sum += value;
  return sum;
}

function arraySum(values: Float64Array, initial: number): number {
  let sum = initial;
  for (let i = 0; i < values.length; i++) sum += values[i]!;
  return sum;
}

function arrayProduct(values: Float64Array, initial: number): number {
  let product = initial;
  for (let i = 0; i < values.length; i++) product *= values[i]!;
  return product;
}

function show(value: number): void {
  console.log(value, Object.is(value, -0), Number.isNaN(value));
}

for (const count of [0, 1, 2, 3, 4, 7, 8, 15, 16, 17, 63, 64, 65, 255, 256, 257]) {
  show(cancellation(count));
  show(repeated(-0, -0, count));
  show(repeated(-0, 0, count));
  show(repeated(0, Number.MIN_VALUE, count));
  show(repeated(Number.MAX_VALUE, Number.MAX_VALUE, count));
  show(repeated(-Infinity, Infinity, count));
  show(repeated(1, NaN, count));
}

for (const values of [
  [], [-0], [-0, -0, -0, -0, -0], [0, -0, 0, -0, 0],
  [9007199254740992, 1, -9007199254740992, -1, 3],
  [Number.MIN_VALUE, Number.MIN_VALUE, -Number.MIN_VALUE],
  [Number.MAX_VALUE, Number.MAX_VALUE, -Number.MAX_VALUE],
  [Infinity, -Infinity, 1], [NaN, 1, 2, 3, 4],
  [1e200, 1e200, 1e-200, 1e-200],
]) {
  const array = new Float64Array(values);
  show(arraySum(array, -0));
  show(arraySum(array, 0));
  show(arrayProduct(array, 1));
}
