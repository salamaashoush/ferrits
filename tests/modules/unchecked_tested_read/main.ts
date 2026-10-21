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
// A read stored whole into a name the program tests later is the same read:
// `const nextP = parts[++i]` beside `nextP === undefined`, Hono's trie router.
const parts = ["salama", "ashoush"];
let at = 0;
for (const part of parts) {
  const next = parts[++at];
  console.log(part, next === undefined ? "last" : next);
}
// And one stored into a name declared present, which a test then reads.
class Trie {
  #children: Record<string, Trie> = Object.create(null);
  insert(tokens: readonly string[]): number {
    let node: Trie = this;
    let made = 0;
    for (const token of tokens) {
      let next: Trie;
      next = node.#children[token];
      if (!next) {
        next = node.#children[token] = new Trie();
        made++;
      }
      node = next;
    }
    return made;
  }
}
const trie = new Trie();
console.log(trie.insert(["/", "a"]), trie.insert(["/", "a", "b"]), trie.insert(["/"]));
// A union of arrays read past its end under a test, inside a nested function.
const compose = (middleware: [[Function, unknown], unknown][] | [[Function]][]) => {
  return (n: number) => {
    return dispatch(0);
    function dispatch(i: number): number {
      if (middleware[i]) return 1 + dispatch(i + 1);
      return n;
    }
  };
};
console.log(compose([])(5), compose([[[() => 1, 2], 3]])(7));
