// A generic class declared in a body that reads nothing of the body and is
// only constructed: one class per set of type arguments, as a module's own
// generic class is. Hono's prepared router extends its router this way.
class Store<T> {
  protected items: T[] = [];
  add(item: T): void {
    this.items.push(item);
  }
  protected all(): T[] {
    return this.items;
  }
}

const exported = (names: string[]): [string[], number[]] => {
  const Exporting = class<T> extends Store<T> {
    exportAll(): T[] {
      return this.all();
    }
  };
  const words = new Exporting<string>();
  const sizes = new Exporting<number>();
  for (const name of names) {
    words.add(name);
    sizes.add(name.length);
  }
  return [words.exportAll(), sizes.exportAll()];
};

console.log(exported(["salama", "ashoush"]));
console.log(exported([]));
