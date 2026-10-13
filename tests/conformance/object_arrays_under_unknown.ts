// An array of objects under an `unknown`: layouts, class instances and a
// union told apart by a discriminant, alone, nested, with a slot left empty
// and inside a record. The array says what its slots hold by the id a boxed
// object of that type carries, so it is written out, copied and read back at
// its own type as the objects that went in.
interface Added { name: string; version: string }
class Pet {
  name: string;
  constructor(name: string) {
    this.name = name;
  }
}
type Shape = { kind: "circle"; r: number } | { kind: "rect"; w: number; h: number };

function show(label: string, value: unknown): void {
  console.log(label, Array.isArray(value), typeof value, JSON.stringify(value));
}

const added: Added[] = [{ name: "a", version: "1" }, { name: "b", version: "2" }];
show("layouts", added);
const pets: Pet[] = [new Pet("rex")];
show("classes", pets);
const shapes: Shape[] = [{ kind: "circle", r: 1 }, { kind: "rect", w: 2, h: 3 }];
show("unions", shapes);
const nested: Added[][] = [added, []];
show("nested", nested);
const maybe: (Added | undefined)[] = [added[0], undefined];
show("optional", maybe);
show("in a record", { manifest: { added }, count: added.length });

// The array read back at its own type holds the objects that went in.
const held: unknown = added;
const back = held as Added[];
console.log(back.length, back[1]!.name, back[0] === added[0]);
const copy = structuredClone(held) as Added[];
console.log(copy.length, copy[0]!.name, copy[0] === added[0]);
export {};
