import { strictEqual } from "node:assert";

class Fields {
  text?: string;
  count?: number;
  flag?: boolean;
  integer?: bigint;
}
const fields = new Fields();
fields.text = "example";
fields.count = 42;
fields.flag = true;
fields.integer = 123n;
delete fields.text;
delete fields.count;
delete fields.flag;
delete fields.integer;
strictEqual(fields.text, undefined);
strictEqual(fields.count, undefined);
strictEqual(fields.flag, undefined);
strictEqual(fields.integer, undefined);
const object: { text?: string } = { text: "example" };
delete object.text;
strictEqual(object.text, undefined);
console.log("deleted fields are undefined");
