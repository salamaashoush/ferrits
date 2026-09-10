interface Properties {
  readonly fixed: number;
  readonly [key: string]: unknown;
}
function inspect(value: Properties, key: string): void {
  console.log(key in value, Object.hasOwn(value, key), value[key]);
}
const first = { fixed: 1, present: undefined };
const second = { fixed: 2, extra: "value" };
inspect(first, "present");
inspect(first, "extra");
inspect(second, "extra");
inspect(second, "missing");
function inherited(value: Properties, key: string): void {
  console.log(key in value, Object.hasOwn(value, key));
}
inherited(first, "toString");
inherited(second, "constructor");

function optional(value: { fixed: number; present?: unknown }): void {
  inspect(value, "present");
  value.present = undefined;
  inspect(value, "present");
  console.log(Reflect.deleteProperty(value, "present"));
  inspect(value, "present");
}
optional({ fixed: 3 });
