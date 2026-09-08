// A function declared inside a body is a closure bound to its name where it
// is written, the way `const f = function f() {}` is: it captures what the
// enclosing frame has bound, is a value like any other, and lives in a nested
// block as well. `t_nested_function_hoisted_reject.ts` is the half that is
// not: a use above the declaration, which JavaScript hoists and this refuses.
function outer(base: number): string {
  const scale = 3;
  function inner(n: number): number {
    return (n + base) * scale;
  }
  function twice(f: (n: number) => number, n: number): number {
    return f(f(n));
  }
  // One that calls itself captures its own binding, which is a cell made
  // before the closure the way `const f = (() => f())` already is.
  function fact(k: number): number {
    return k <= 1 ? 1 : k * fact(k - 1);
  }
  const words: string[] = [];
  function push(s: string): void {
    words.push(s);
  }
  push(String(inner(1)));
  push(String(twice(inner, 1)));
  push(String(fact(5)));
  if (base > 0) {
    function deep(): string { return `deep${base}`; }
    push(deep());
  }
  return words.join("|");
}
console.log(outer(2), outer(-1));
