// A `??` or `||` whose right side may itself be absent answers something
// that may be absent, so the `??` written around it still tests. Typed as the
// left without its absence, the outer test was built as one that never
// passes, and `next ?? lookup() ?? fallback` answered the lookup's
// `undefined`.

class Node {
  id: number;
  child: Node | undefined;
  constructor(id: number, child: Node | undefined) {
    this.id = id;
    this.child = child;
  }
}

const fallback = new Node(7, undefined);

function lookup(k: number): Node | undefined {
  return k > 100 ? new Node(k, undefined) : undefined;
}

function chained(next: Node | undefined, k: number): Node {
  return next ?? lookup(k) ?? fallback;
}

function grouped(x: Node | undefined, y: Node | undefined): Node {
  return (x ?? y) ?? fallback;
}

function either(x: Node | undefined, y: Node | undefined): Node {
  return (x || y) ?? fallback;
}

function list(next: Node | undefined, k: number): Node[] {
  return [new Node(1, undefined), new Node(2, undefined), next ?? lookup(k) ?? fallback];
}

console.log(chained(undefined, 3).id, chained(undefined, 300).id, chained(new Node(9, undefined), 3).id);
console.log(grouped(undefined, undefined).id, grouped(undefined, new Node(4, undefined)).id);
console.log(either(undefined, undefined).id, either(new Node(5, undefined), undefined).id);
console.log(list(undefined, 3).map((n) => n.id).join(","));
