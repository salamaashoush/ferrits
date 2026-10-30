// An acyclic tree built and dropped, the shape counting is best at: every
// node is freed by its own count, and what is left is allocation and free.

class Node {
  left: Node | null;
  right: Node | null;
  constructor(left: Node | null, right: Node | null) {
    this.left = left;
    this.right = right;
  }
}
function make(d: number): Node { return d === 0 ? new Node(null, null) : new Node(make(d - 1), make(d - 1)); }
function check(n: Node): number { return 1 + (n.left === null ? 0 : check(n.left) + check(n.right!)); }
let sum = 0;
const long = make(16);
for (let i = 0; i < 400; i++) sum += check(make(12));
console.log(sum + check(long));
