import { strictEqual } from "node:assert";
class StaticFields {
  value?: string;
}
const value = new StaticFields();
strictEqual(value.value, undefined);
value.value = "example";
strictEqual(value.value, "example");
delete value.value;
strictEqual(value.value, undefined);
console.log("unobserved class presence passed");
