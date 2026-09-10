function present(value: unknown): NonNullable<unknown> {
  if (value == null) throw new Error("absent");
  return value;
}
console.log(present(1.75), present(false), present("value"));
console.log(present({ value: 2 }), present([1, 2]));
for (const value of [null, undefined]) {
  try { present(value); } catch (error) {
    console.log(error instanceof Error ? error.message : "unexpected");
  }
}

function undefinedValue(value: unknown): string {
  if (value === undefined) {
    const absent: undefined = value;
    return String(absent);
  }
  return "present";
}
console.log(undefinedValue(undefined), undefinedValue(null), undefinedValue(0));

function nullValue(value: unknown): string {
  if (value === null) {
    const absent: null = value;
    return String(absent);
  }
  return "present";
}
console.log(nullValue(null), nullValue(undefined), nullValue(false));
const optionalNumbers = [null, undefined, 1.5];
console.log(optionalNumbers[0], optionalNumbers[1], optionalNumbers[2]);

function withoutNull(value: unknown): unknown {
  if (value === null) return "null";
  return value === undefined ? "undefined" : value;
}
console.log(withoutNull(null), withoutNull(undefined), withoutNull(false), withoutNull(2.5));

function isText(value: unknown): value is string { return typeof value === "string"; }
function nonText(value: unknown): unknown {
  if (isText(value)) return "text";
  if (value === undefined) return "undefined";
  return value;
}
console.log(nonText("value"), nonText(undefined), nonText(null), nonText(1.25));

function truthy(value: unknown): NonNullable<unknown> {
  if (value) return value;
  return "falsy";
}
console.log(truthy(false), truthy(0), truthy(""), truthy(undefined), truthy("present"));
