// Two shapes from tsc-ts's own source. An `instanceof` test over two
// subclasses narrows to the union of them, which is a base-typed value again
// wherever the base is wanted; and a parameter whose default may itself be
// `undefined` stays what it was declared inside the body.
class Node {
  kind = 0;
}
class ArrayLit extends Node {
  items: number[] = [1, 2];
}
class ObjectLit extends Node {
  keys: string[] = ["Salama"];
}
class Other extends Node {}

function pattern(node: Node): string {
  return node instanceof ArrayLit ? `array of ${node.items.length}` : `node ${node.kind}`;
}
function visit(node: Node): string {
  if (node instanceof ArrayLit || node instanceof ObjectLit) return pattern(node);
  return "other";
}
console.log(visit(new ArrayLit()), visit(new ObjectLit()), visit(new Other()));

class Tracker {
  n = 3;
}
function build(flags: number, tracker: Tracker | undefined = undefined): number {
  return flags + (tracker?.n ?? 0);
}
class Info {
  readonly at: Tracker | undefined;
  constructor(at: Tracker | undefined = undefined) {
    this.at = at;
  }
}
console.log(build(1), build(1, new Tracker()), new Info().at, new Info(new Tracker()).at?.n);
