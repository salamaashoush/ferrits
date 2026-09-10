// tsc-rejects: TS18046
function changed(value: unknown): string {
  const kind = typeof value;
  value = 1;
  if (kind === "string") return value.toUpperCase();
  return "other";
}
