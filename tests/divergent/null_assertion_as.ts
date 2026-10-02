// irreconcilable: no flag moves the check, it is where the claim is visible.
// `x as T` over a `T | undefined` is `x!` written the other way round, and it
// is checked where `x!` is: at the assertion, which throws here where node
// throws one read later. Unchecked, the absent value was a null pointer read
// as an object, and the program crashed instead of throwing.
function get(k: number): { a: number } | undefined {
  return k > 0 ? { a: k } : undefined;
}
const held = get(0) as { a: number };
console.log(held);
