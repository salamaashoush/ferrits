/// <reference path="./ambient_modules/types.d.ts" />
import type { Record, Box } from "ambient-facade";
import type { Entry } from "ambient-strings";
const record: Record = { entry: { value: 7 }, label: "ambient" };
const box: Box<string> = { item: "box" };
const text: Entry = { value: "separate" };
console.log(record.entry.value, record.label, box.item, text.value);
