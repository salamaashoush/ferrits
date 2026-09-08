// `S["ast"]` inside a generic interface, instantiated by an annotation read
// ahead of the walk. The interface it is instantiated with has no fields yet
// at that point, so the read answers nothing; that used to be kept as the
// instantiation's answer, and `W<Plain>["x"]` was `undefined` for the rest
// of the program. A layout with no fields at all marks the instantiation
// provisional now, the way an unfilled base does, and the walk builds it
// again once the interface is filled.
declare const early: W<Plain>["x"];
interface Node_ { readonly _tag: string }
interface StringNode extends Node_ { readonly _tag: "String" }
interface Plain { readonly Type: string; readonly ast: StringNode }
interface Constraint { readonly ast: Node_ }
interface W<S extends Constraint> { readonly x: S["ast"]; readonly y: number }
const w: W<Plain> = { x: { _tag: "String" }, y: 1 };
console.log(w.x._tag, w.y);
