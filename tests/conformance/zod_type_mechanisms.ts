// Wave 6A conformance: recursive object type aliases with index signatures,
// `interface extends` builtin surfaces, recursive sum union aliases,
// `typeof` on `as const` objects with primitive casts, and deferred conditional
// types.

const version = {
  major: 4,
  minor: 5,
  patch: 1 as number,
} as const;

interface Meta {
  version: typeof version;
}

type SchemaNode = {
  [k: string]: unknown;
  type?: string;
  items?: SchemaNode;
  allOf?: SchemaNode[];
};

interface ObjectNode extends SchemaNode {
  type: "object";
  required?: string[];
}

interface CustomBlob extends Blob {
  readonly label: string;
}

type TreeBranch = { children: TreeVal[] };
type TreeVal = number | string | TreeBranch;

function sumTree(node: TreeVal): number {
  if (typeof node === "number") return node;
  if (typeof node === "string") return node.length;
  let total = 0;
  for (const c of node.children) total += sumTree(c);
  return total;
}

const meta: Meta = { version };
console.log("version:", meta.version.major, meta.version.minor, meta.version.patch);

const objNode: ObjectNode = {
  type: "object" as const,
  required: ["id"],
  items: { type: "string" },
};
console.log("schema:", objNode.type, objNode.required, objNode.items?.type);

const tree: TreeVal = {
  children: [10, "abc", { children: [5] }],
};
console.log("tree sum:", sumTree(tree));

const cb: CustomBlob = {
  size: 5,
  type: "text/plain",
  label: "ok",
};
console.log("custom blob:", cb.size, cb.type, cb.label);
