/// <reference path="./ambient_modules/builtin.d.ts" />
import { basename, type PathLabel, type Extra } from "node:path";
const label: PathLabel = { label: "typed" };
const entry: Extra.Entry = { value: 7 };
console.log(basename("/tmp/file.ts"), label.label, entry.value);
