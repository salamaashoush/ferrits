/// <reference path="./ambient_modules/assignment.d.ts" />
import type { Entry, Box, Nested } from "assigned-types";
const entry: Entry = { value: 7 };
const box: Box<string> = { item: "box" };
const nested: Nested.Text = { value: "nested" };
console.log(entry.value, box.item, nested.value);
import type * as Assigned from "assigned-types";
import type * as Renamed from "./ambient_modules/renamed.js";
const deep: Assigned.Box<Assigned.Nested.Text> = { item: { value: "deep" } };
const publicEntry: Renamed.Entry = { value: 9 };
const privateEntry: Renamed.Local = { hidden: "private" };
console.log(deep.item.value, publicEntry.value, privateEntry.hidden);

import type { Renamed as NamedTree } from "./ambient_modules/renamed.js";
const tree: Renamed.Renamed<number> = { value: 11, children: [] };
const namedTree: NamedTree<number> = tree;
function read<Tree>(value: Renamed.Renamed<number>, hint: Tree): number {
  console.log(hint);
  return value.value;
}
console.log(read(namedTree, "shadow"), namedTree.children.length);
