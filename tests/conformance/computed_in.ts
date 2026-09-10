import querystring from "node:querystring";

function hasField(key: string, value: { present: undefined; optional?: number }): boolean {
  return key in value;
}
console.log(hasField("present", { present: undefined }), hasField("optional", { present: undefined }));
console.log(hasField("optional", { present: undefined, optional: undefined }), hasField("missing", { present: undefined }));
console.log(hasField("toString", { present: undefined }), hasField("constructor", { present: undefined }));
function hasNumber(key: number, value: { 1: string; 2: string }): boolean { return key in value; }
console.log(hasNumber(1, { 1: "one", 2: "two" }), hasNumber(3, { 1: "one", 2: "two" }));
function hasRecord(key: string, value: Record<string, number | undefined>): boolean { return key in value; }
console.log(hasRecord("present", { present: undefined }), hasRecord("missing", {}), hasRecord("toString", {}));
let order = "";
function key(): string { order += "key;"; return "value"; }
function object(): { value: number } { order += "object;"; return { value: 1 }; }
console.log(key() in object(), order);

function own(value: { a: number; b: number }, key: string): boolean {
  return Object.hasOwn(value, key);
}
console.log(own({ a: 1, b: 2 }, "a"), own({ b: 2, a: 1 }, "b"), own({ a: 1, b: 2 }, "constructor"));
function inherited(value: { toString?: unknown }, key: string): void {
  console.log(key in value, Object.hasOwn(value, key));
}
inherited({}, "toString");
inherited({ toString: undefined }, "toString");
let selected = "before";
function changeKey(): { before: undefined } {
  selected = "after";
  return { before: undefined };
}
console.log(selected in changeKey(), selected);
function numericRecord(key: number, value: Record<string, number>): boolean {
  return key in value;
}
console.log(numericRecord(-0, { "0": 1 }), numericRecord(NaN, { NaN: 1 }), numericRecord(Infinity, { Infinity: 1 }));
const parsed = querystring.parse("present=one");
const inheritedKey: string = "toString";
console.log("present" in parsed, inheritedKey in parsed, "constructor" in parsed);
function unknownFields(value: { item?: unknown }): void {
  const spread = { item: "kept", ...value };
  const assigned: { item?: unknown } = { item: "kept" };
  Object.assign(assigned, value);
  console.log(Object.hasOwn(value, "item"), Object.keys(value).join(","), spread.item, assigned.item);
}
unknownFields({});
unknownFields({ item: undefined });
