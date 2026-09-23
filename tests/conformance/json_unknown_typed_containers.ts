// A typed container widened into an `unknown` keeps its slots as they were:
// `JSON.stringify` writes a `number[]`, a `string[]`, a `boolean[]` and a
// `Record<string, number>` from their own slots, however deep.
const counts: Record<string, number> = { a: 1, b: 2.5 };
const nums: number[] = [1.5, 2, -3];
const words: string[] = ["x", "y"];
const flags: boolean[] = [true, false];
const grid: number[][] = [[1], [2, 3]];
const whole: unknown = [counts, nums, words, flags, grid, "s", null, true];
console.log(JSON.stringify(whole));
const one: unknown = nums;
const two: unknown = counts;
console.log(JSON.stringify(one), JSON.stringify(two));
let total = 0;
for (let i = 0; i < 3; i++) total += nums[i] ?? 0;
console.log(total);
