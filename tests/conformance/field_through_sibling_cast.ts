// A field read through a cast to a sibling class: node reads the field off
// whatever object is there, so the read is that object's own wherever a
// class under the same base declares the field with the same type.
class Node { kind: number; constructor(k: number) { this.kind = k; } }
class TypeOperator extends Node { operator: number; constructor(op: number) { super(1); this.operator = op; } }
class PrefixUnary extends Node { operator: number; operand = "x"; constructor(op: number) { super(2); this.operator = op; } }
class Other extends Node { other = 3; }
function opOf(n: Node): number { return (n as PrefixUnary).operator; }
function kindOf(n: Node): number { return (n as PrefixUnary).kind; }
const nodes: Node[] = [new TypeOperator(143), new PrefixUnary(40), new Other(9)];
console.log(opOf(nodes[0]!), opOf(nodes[1]!), kindOf(nodes[2]!));

// The class declaring the field may be one nothing makes, its subclasses being
// what is made.
abstract class Kind { flags: number; constructor(f: number) { this.flags = f; } }
abstract class UnionOrIntersection extends Kind { types: Kind[] = []; }
class Union extends UnionOrIntersection {}
class Intersection extends UnionOrIntersection {}
class Intrinsic extends Kind {}
function typesOf(t: Kind): Kind[] { return (t as UnionOrIntersection).types; }
const u = new Union(1); u.types.push(new Intrinsic(2), new Intrinsic(3));
const i = new Intersection(4); i.types.push(u);
console.log(typesOf(u).length, typesOf(i).length, typesOf(i)[0]!.flags);
