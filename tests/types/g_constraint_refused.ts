// tsc-rejects: TS2345
//
// A type argument has to satisfy its parameter's bound. This was accepted for
// as long as generics have existed here: a constraint was read as the answer
// for a parameter nothing pinned and never as a bound on one that was, so
// `len(42)` compiled and `tsc` refused it.
//
// The bound is not an assignment, which is why `satisfies_bound` is its own
// predicate: the body is monomorphised on the type that arrives, so what it
// asks for is a shape rather than a slot the pointer can be reused in.
// `g_constraint.ts` beside this is the other half, where `string` satisfies
// `{ length: number }` and no `string` may be stored in one.
function len<T extends { length: number }>(x: T): number {
  return x.length;
}

console.log(len(42));
