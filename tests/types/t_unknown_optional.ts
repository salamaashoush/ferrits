function numberView(value: unknown): number | null | undefined {
  return value as number | null | undefined;
}
console.log(numberView(undefined) === undefined, numberView(null) === null, numberView(3));
function booleanView(value: unknown): boolean | undefined {
  return value as boolean | undefined;
}
console.log(booleanView(undefined) === undefined, booleanView(false), booleanView(true));
function callView(value: unknown): number | undefined {
  const fn = value as (() => number) | undefined;
  return fn?.();
}
console.log(callView(undefined), callView((): number => 7));
