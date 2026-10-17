// An interface beside a `const` of its name holding a class expression, the
// way Effect 4 writes every `SchemaAST` and `SchemaIssue` node: the type
// names the class, so a union of them is a union of classes, and a guard
// intersecting one with members it already has narrows to it.
interface Node { readonly _tag: string; toString(): string }
abstract class NodeImpl implements Node {
  abstract readonly _tag: string
  toString() { return `<${this._tag}>` }
}
interface Unknown extends Node { readonly _tag: "Unknown"; expected(): string }
interface Str extends Node { readonly _tag: "Str"; readonly min: number }
type AST = Unknown | Str
const Unknown: new () => Unknown = class extends NodeImpl {
  readonly _tag = "Unknown"
  expected() { return "unknown" }
}
const Str: new (min: number) => Str = class extends NodeImpl {
  readonly _tag = "Str"
  readonly min: number
  constructor(min: number) { super(); this.min = min }
}
const unknown = new Unknown()
function same<A extends AST>(from: AST, to: A): A { return from._tag === to._tag ? to : to }
const asts: AST[] = [unknown, new Str(3)]
for (const a of asts) console.log(a._tag, a.toString(), a._tag === "Str" ? a.min : a.expected())
console.log(same(unknown, unknown)._tag)
function tagged(a: AST): a is AST & { readonly _tag: string } {
  return a._tag.length > 0
}
for (const a of asts) if (tagged(a)) console.log(a._tag)
