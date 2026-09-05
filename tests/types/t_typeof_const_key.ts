const TypeId = "~fixture/Branded";

interface Branded {
  readonly [TypeId]: typeof TypeId;
  readonly v: number;
}

const b: Branded = { [TypeId]: TypeId, v: 3 };

console.log(b[TypeId], b.v);
