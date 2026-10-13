// A function declaration is hoisted to the top of the body that declares it,
// so a statement above it may call it. It is a closure made as early as what
// it captured allows, which here is the top: it captures nothing.
function outer(): number {
  const v = later(2);
  function later(n: number): number { return n * 2; }
  return v;
}
console.log(outer());
