// `Promise.resolve` of a literal at a union type settles as the union, and
// the members read back off what it resolved.

type R = { done: false; value: string } | { done: true; value: undefined };
async function m(): Promise<void> {
  const a = await Promise.resolve<R>({ done: false, value: "x" });
  console.log("a", a.done, a.value);
  const r: R = { done: false, value: "y" };
  const b = await Promise.resolve(r);
  console.log("b", b.done, b.value);
  const c = await Promise.resolve<IteratorResult<string, undefined>>({ done: false, value: "w" });
  console.log("c", c.done, c.value);
  const lit = await Promise.resolve({ done: false, value: "v" });
  console.log("d", lit.done, lit.value);
}
m();
