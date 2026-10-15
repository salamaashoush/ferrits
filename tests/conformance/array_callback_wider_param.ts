// A function whose parameter is wider than the array's element, passed to
// an array method by name: each element is handed over converted, a view
// as the `unknown` the function reads and a number boxed.
interface TopLinks { links: Record<string, string>; bins: string[] }
interface State { root?: TopLinks; n: number }
function isTop(value: unknown): value is TopLinks {
  const top = value as TopLinks | undefined;
  return typeof top === "object" && top !== null && Array.isArray(top.bins);
}
const parsed: unknown = JSON.parse('{"n":1,"root":{"links":{},"bins":[]}}');
const state = parsed as State;
console.log(isTop(state.root));
const list = [state.root];
console.log(list.every((t) => isTop(t)));
console.log(list.every(isTop));
const show = (value: unknown): string => typeof value;
console.log(list.filter(isTop).length, [1, 2].map(show), [undefined, state.root].some(isTop), [3].reduce((acc: unknown, n) => `${acc}${n}`, "x"));
export {};
