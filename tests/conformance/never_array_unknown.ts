// Widening `never[]` and `[]` to `unknown` / `any`.
const a: any = [] as any;
const u: unknown = [] as unknown;
const empty: never[] = [];
const fromNever: unknown = empty;
const fromNeverAny: any = empty as any;

console.log(Array.isArray(a), JSON.stringify(a));
console.log(Array.isArray(u), JSON.stringify(u));
console.log(Array.isArray(fromNever), JSON.stringify(fromNever));
console.log(Array.isArray(fromNeverAny), JSON.stringify(fromNeverAny));

function acceptUnknown(x: unknown): string {
  return `${Array.isArray(x)}:${JSON.stringify(x)}`;
}
console.log(acceptUnknown([]));
console.log(acceptUnknown(empty));
