// A generic interface over a generic base, `Alias<S> extends Union<readonly
// [S, Undefined]>`, reached by an annotation: every `const` in the program
// used to be typed before any file's interfaces were filled, for the string
// a computed key reads, and that typed `Str["ast"]` while `Str` had no
// fields and kept the instantiation. Only the names are read that early
// now, and the types once the file's own interfaces are whole.
interface Node_ { readonly _tag: string }
interface UndefinedNode extends Node_ { readonly _tag: "Undefined" }
interface StringNode extends Node_ { readonly _tag: "String" }
interface Bottom<T, E, Ast extends Node_, Rebuild> { readonly Type: T; readonly Encoded: E; readonly ast: Ast; readonly Rebuild: Rebuild }
interface Undefined extends Bottom<undefined, undefined, UndefinedNode, Undefined> {}
interface Str extends Bottom<string, string, StringNode, Str> {}
interface Constraint { readonly ast: Node_ }
type AstOf<Members extends ReadonlyArray<Constraint>> = { [K in keyof Members]: Members[K]["ast"] }[number];
interface UnionNode<A extends Node_> extends Node_ { readonly _tag: "Union"; readonly types: readonly [A, ...A[]] }
interface Union<Members extends ReadonlyArray<Constraint>> extends Bottom<unknown, unknown, UnionNode<AstOf<Members>>, Union<Members>> {}
interface UndefinedOr<S extends Constraint> extends Union<readonly [S, Undefined]> {}
type Member = UndefinedOr<Str>["ast"]["types"][number];
const x: Member = { _tag: "Undefined" };
const y: Member = { _tag: "String" };
const node: UndefinedOr<Str>["ast"] = { _tag: "Union", types: [x, y] };
console.log(x._tag, y._tag, node.types.length, node._tag);
