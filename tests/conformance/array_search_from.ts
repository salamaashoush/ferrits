// An array searched from an index, and sliced to an end that is not there.
//
// `indexOf` and `includes` take where to start and `lastIndexOf` where to
// stop, each counted from the end where it is negative. `slice` takes
// `undefined` for either end as the end left off, which is not the `NaN` a
// program computed: that one is zero. `includes` finds a `NaN`, the one
// value `indexOf` cannot.
const lines = ["a", "b", "c", "d"];
const end = lines.findIndex((l) => l === "z");
console.log(lines.slice(1, end < 0 ? undefined : end).join(","), lines.slice(0, lines.indexOf("c")).join(","));
console.log(lines.slice(undefined, 2).join(","), lines.slice(1, NaN).length, lines.slice(-2).join(","));
const parts = ["x", "v", "y", "v"];
console.log(parts.indexOf("v", 2), parts.lastIndexOf("v", 2), parts.includes("x", 1));
console.log(parts.indexOf("v", -1), parts.indexOf("v", -9), parts.indexOf("v", 9), parts.indexOf("v", NaN));
console.log(parts.lastIndexOf("v", -2), parts.lastIndexOf("v", -9), parts.lastIndexOf("v", 9), parts.lastIndexOf("x", 0));
const nums = [1, 2, 3, 2, NaN];
console.log(nums.indexOf(2, 2), nums.lastIndexOf(2, 2), nums.includes(NaN, 4), nums.includes(1, -4), nums.indexOf(2, 1.9));
const odd: number = Number("zz");
console.log(nums.includes(NaN), nums.includes(odd), nums.indexOf(NaN), [0.5, odd].includes(odd), [1, 2].includes(odd));
export {};
