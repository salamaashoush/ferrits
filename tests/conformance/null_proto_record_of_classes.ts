// `Object.create(null)` returned from a function that says nothing of what it
// holds is a record of nothing until a place says: the field it initialises
// is a record of instances, and what is stored in it is counted as one.
const createNullObject = () => Object.create(null);
class Node {
  value = 7;
  kids: Record<string, Node> = createNullObject();
}
const root = new Node();
root.kids["a"] = new Node();
const a = root.kids["a"]!;
a.kids["b"] = new Node();
a.kids["b"]!.value = 9;
console.log(Object.keys(root.kids), Object.keys(a.kids), root.kids["a"]!.kids["b"]!.value);
delete root.kids["a"];
console.log(Object.keys(root.kids), a.kids["b"]!.value);
