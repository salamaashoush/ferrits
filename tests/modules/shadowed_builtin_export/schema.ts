// A module's own `Error` shadows the global one, here and through every
// import of it: Effect's `Schema.Error` is a `const` of this spelling, and
// reading the builtin class for it made the call a constructor missing `new`.
export const Error: { (identifier: string): (n: number) => string } =
  (identifier: string) => (n: number) => `${identifier}:${n}`;
export function inside(): string {
  return Error("in")(1);
}
