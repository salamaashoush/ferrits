// A tuple's methods are an array's, and this compiler had none of them:
// `Promise.all` over three promises answers a tuple, and `.map` on what it
// answered did not compile. Each method runs on a copy of the positions,
// which nothing here can tell from the tuple.
const nums: [number, number, number] = [3, 1, 2];
console.log(nums.map((x) => x * 2).join(","), nums.filter((x) => x > 1).length);
console.log(nums.slice(1), nums.indexOf(2), nums.includes(4), nums.at(-1));
console.log(nums.reduce((a, x) => a + x, 0), nums.some((x) => x > 2), nums.every((x) => x > 0));
console.log(nums.find((x) => x < 3), nums.findIndex((x) => x === 2), nums.findLast((x) => x > 0));
console.log(nums.toSorted((a, b) => a - b), nums.toReversed(), nums.with(0, 9), nums);
console.log(nums.concat([4, 5]).length, [...nums.keys()], [...nums.entries()].length, nums.toString());
console.log(nums.flatMap((x) => [x, x]).length, nums.join("-"));
let seen = 0;
nums.forEach((x, i) => {
  seen += x * (i + 1);
});
console.log(seen);

const mixed: [string, number, boolean] = ["a", 1, true];
console.log(mixed.map((x) => typeof x).join(","), mixed.slice(0, 2), mixed.indexOf(1));
for (const v of mixed.values()) console.log(v);

function double(x: number): number {
  return x * 2;
}
console.log(nums.map(double));

const [a, b, c] = await Promise.all([Promise.resolve(1), Promise.resolve("two"), Promise.resolve(3)]);
const all = await Promise.all([Promise.resolve(10), Promise.resolve(20), Promise.resolve(30)]);
console.log(a, b, c, all.map((x) => x / 10).join(","), all.reduce((s, x) => s + x, 0));

export {};
