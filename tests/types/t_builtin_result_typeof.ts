// Declaration queries can read a builtin's fixed result before the value
// initializer is checked. Calls still receive ordinary argument validation.
export const Yield = Symbol.for("effect-test/Yield");
export type Yield = typeof Yield;

function label(value: Yield): string {
  return value.description ?? "missing";
}

const count = Number("42");
type Count = typeof count;
function next(value: Count): number {
  return value + 1;
}

console.log(label(Yield), next(count));

// A lexical binding named like a builtin keeps its declared result.
function shadow(): string {
  const Symbol = { for: (key: string): number => key.length };
  const value: number = Symbol.for("local");
  const copy: typeof value = value;
  return String(copy);
}
console.log(shadow());
