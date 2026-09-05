const TypeId = "~fixture/Thing";
const Other: "~fixture/Other" = "~fixture/Other";

interface Thing {
  readonly [TypeId]: string;
  readonly [Other]: number;
  readonly kind: string;
}

class Held {
  readonly [TypeId] = TypeId;
  readonly kind: string = "held";
}

const t: Thing = { [TypeId]: "brand", [Other]: 2, kind: "one" };
const h = new Held();

console.log(t[TypeId], t[Other], t.kind);
console.log(h[TypeId], h.kind);
console.log(JSON.stringify(t));
