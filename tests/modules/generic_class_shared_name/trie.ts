// `new Node()` here is this file's generic `Node`, which the check stage
// instantiated, and not the other file's class of the same name.
export class Node<T> {
  #children: Record<string, Node<T>> = {};
  #values: T[] = [];
  name = "generic";
  insert(key: string, value: T): Node<T> {
    const child = (this.#children[key] ||= new Node());
    child.#values.push(value);
    return child;
  }
  count(key: string): number {
    const child = this.#children[key];
    return child ? child.#values.length : 0;
  }
}
