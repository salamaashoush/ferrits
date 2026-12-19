import { Schema, SchemaTransformation } from "effect";

// 1. Struct + SchemaError verification on invalid input
const Person = Schema.Struct({
  name: Schema.String,
  age: Schema.Number
});
const decodePerson = Schema.decodeUnknownSync(Person);
const okPerson = decodePerson({ name: "Ada", age: 37 });
let caughtTag: string | undefined;
let caughtInstance = false;
try {
  decodePerson({ name: "Ada", age: "not-a-number" });
} catch (e) {
  caughtTag = (e as { _tag?: string })?._tag;
  caughtInstance = e instanceof Schema.SchemaError;
}

// 2. Schema.Class + Schema.TaggedErrorClass
class User extends Schema.Class<User>("User")({
  id: Schema.Number,
  email: Schema.String
}) {
  label() {
    return `${this.id}:${this.email}`;
  }
}
const user = Schema.decodeUnknownSync(User)({ id: 7, email: "ada@example.com" });

class NotFoundError extends Schema.TaggedError<NotFoundError>()("NotFoundError", {
  resource: Schema.String
}) {}
const nf = new NotFoundError({ resource: "user:7" });

// 3. Union + Literals
const Event = Schema.Union([
  Schema.Struct({ _tag: Schema.Literal("Click"), x: Schema.Number }),
  Schema.Struct({ _tag: Schema.Literal("Key"), key: Schema.Literals(["Enter", "Escape"]) })
]);
const ev1 = Schema.decodeUnknownSync(Event)({ _tag: "Click", x: 12 });
const ev2 = Schema.decodeUnknownSync(Event)({ _tag: "Key", key: "Enter" });

// 4. Recursive schema via Schema.suspend
interface Tree {
  readonly value: number;
  readonly children: ReadonlyArray<Tree>;
}
const TreeSchema: Schema.Codec<Tree> = Schema.Struct({
  value: Schema.Number,
  children: Schema.Array(Schema.suspend(() => TreeSchema))
});
const tree = Schema.decodeUnknownSync(TreeSchema)({
  value: 1,
  children: [{ value: 2, children: [] }, { value: 3, children: [{ value: 4, children: [] }] }]
});
function sumTree(t: Tree): number {
  return t.value + t.children.reduce((acc, c) => acc + sumTree(c), 0);
}

// 5. Custom transform + encodeSync round-trip + brand
const PositiveId = Schema.Number.pipe(Schema.brand("PositiveId"));
const NumberFromCSV = Schema.String.pipe(
  Schema.decodeTo(
    Schema.Array(Schema.FiniteFromString),
    SchemaTransformation.transform({
      decode: (s) => s.split(","),
      encode: (arr) => arr.join(",")
    })
  )
);
const csvDecoded = Schema.decodeUnknownSync(NumberFromCSV)("10,20,30");
const csvEncoded = Schema.encodeSync(NumberFromCSV)(csvDecoded);
const branded = Schema.decodeUnknownSync(PositiveId)(42);

console.log(JSON.stringify({
  okPerson,
  caughtTag,
  caughtInstance,
  userLabel: user.label(),
  nfTag: nf._tag,
  nfRes: nf.resource,
  ev1,
  ev2,
  treeSum: sumTree(tree),
  csvDecoded,
  csvEncoded,
  branded
}));
