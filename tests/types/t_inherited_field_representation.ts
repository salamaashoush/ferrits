class Root { value: number = 1; }
class Left extends Root {}
class Right extends Root {}
class Leaf extends Left { override value: number = 2.25; }
function write(root: Root): void { root.value = 0.5; }
function read(root: Root): number { return root.value; }
const left = new Left();
const right = new Right();
const leaf = new Leaf();
write(left);
console.log(left.value, read(left), right.value, leaf.value, read(leaf));
