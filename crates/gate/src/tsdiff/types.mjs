// What tsc says each identifier read and each `a.b` holds, as the kinds of
// value it admits. One line of JSON per site, offsets in UTF-16 units.
//
// node types.mjs <typescript package dir> <tsconfig.json>

import { pathToFileURL } from "node:url";

const [pkg, project] = process.argv.slice(2);
const load = (rel) => import(pathToFileURL(`${pkg}/dist/${rel}`).href);
const { API, TypeFlags: F } = await load("api/sync/api.js");
const { isIdentifier, isPropertyAccessExpression } = await load("ast/is.generated.js");
const { isTypeNode } = await load("ast/is.js");

const api = new API({ cwd: process.cwd() });
const snapshot = api.updateSnapshot({ openProjects: [project] });
const p = snapshot.getProjects()[0];

function kinds(t, out, depth) {
  if (depth > 16) return false;
  const f = t.flags;
  if (t.isErrorType()) return false;
  if (f & F.Union) {
    for (const m of t.getTypes()) if (!kinds(m, out, depth + 1)) return false;
    return true;
  }
  if (f & F.Intersection) {
    const prims = new Set();
    for (const m of t.getTypes()) if (m.flags & F.Primitive) kinds(m, prims, depth + 1);
    if (prims.size === 0) out.add("object");
    for (const k of prims) out.add(k);
    return true;
  }
  if (f & F.Any) out.add("any");
  else if (f & F.Unknown) out.add("unknown");
  else if (f & F.Never) {}
  else if (f & (F.Undefined | F.Void)) out.add("undefined");
  else if (f & F.Null) out.add("null");
  else if (f & (F.StringLike)) out.add("string");
  else if (f & F.NumberLike) out.add("number");
  else if (f & F.BigIntLike) out.add("bigint");
  else if (f & F.BooleanLike) out.add("boolean");
  else if (f & F.ESSymbolLike) out.add("symbol");
  else if (f & (F.Object | F.NonPrimitive)) out.add("object");
  else out.add("param");
  return true;
}

for (const name of p.program.getSourceFileNames()) {
  if (name.includes("/node_modules/") || name.endsWith(".d.ts")) continue;
  const sf = p.program.getSourceFile(name);
  if (!sf) continue;
  const nodes = [];
  const walk = (n) => {
    if (isTypeNode(n)) return;
    if (isIdentifier(n) || isPropertyAccessExpression(n)) nodes.push(n);
    n.forEachChild(walk);
  };
  sf.forEachChild(walk);
  if (nodes.length === 0) continue;
  const types = p.checker.getTypeAtLocation(nodes);
  const lines = [];
  nodes.forEach((n, i) => {
    const t = types[i];
    let k = null;
    let shown = "";
    if (t) {
      const set = new Set();
      if (kinds(t, set, 0)) k = [...set].sort();
      shown = p.checker.typeToString(t);
    }
    lines.push(JSON.stringify({ f: name, s: n.getStart(sf), e: n.end, k, t: shown }));
  });
  process.stdout.write(lines.join("\n") + "\n");
}
api.close();
