function debounceLike<T extends unknown[]>(fn: (...args: T) => void): (...args: T) => void {
  let calls = 0;
  return (...args: T) => { calls++; if (calls % 2 === 0) fn(...args); };
}
const log = debounceLike((a: number, b: string) => console.log(a, b));
log(1, "a"); log(2, "b"); log(3, "c"); log(4, "d");
const { x, ...rest } = { x: 1, y: 2, z: 3 };
console.log(x, rest, Object.keys(rest).length);
const [first, , third = 9, ...others] = [1, 2, undefined, 4, 5];
console.log(first, third, others);
