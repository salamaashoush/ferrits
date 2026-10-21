// Without `noUncheckedIndexedAccess` a read is typed present, and a read past
// the end that a test consumes is `undefined` there, as node's is: what Hono's
// `compose` does with `middleware[i]` once `i` reaches the length.
const words = ["salama", "", "ashoush"];
const nums = [3, 0];
for (let i = 0; i <= words.length; i++) {
  if (words[i]) console.log("word", i, words[i]);
  else console.log("none", i);
}
console.log(!nums[5], nums[5] === undefined, nums[1] == null, nums[0] ?? -1, nums[9] ?? -1);
console.log(words[7] || "fallback", words[0] && words[0].length);
let k = 0;
while (nums[k] !== undefined) k++;
console.log("stopped at", k, nums[3] ? "yes" : "no");
type Step = [[Function]];
function first(steps: Step[], i: number): string {
  return steps[i] ? "step" : "end";
}
console.log(first([[[() => 1]]], 0), first([], 0));
