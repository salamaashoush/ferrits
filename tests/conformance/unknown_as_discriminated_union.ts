// An `unknown` asserted to a union told apart by a discriminant. The value
// behind it may be the union, one of its members, an object of another type
// that has a member's properties, or a record a document was read into; the
// discriminant it carries says which member it is read as.
type Shape =
  | { kind: "circle"; radius: number }
  | { kind: "rect"; width: number; height: number }
  | { kind: "group"; items: Shape[]; label?: string };

function area(shape: Shape): number {
  switch (shape.kind) {
    case "circle":
      return Math.round(Math.PI * shape.radius * shape.radius);
    case "rect":
      return shape.width * shape.height;
    case "group":
      return shape.items.reduce((sum, item) => sum + area(item), 0);
  }
}

function describe(value: unknown): string {
  const shape = value as Shape;
  const label = shape.kind === "group" ? ` ${shape.label ?? "unnamed"}/${shape.items.length}` : "";
  return `${shape.kind}${label} ${area(shape)}`;
}

// The union itself, and a value narrowed to one member where it was declared.
const whole: Shape = Math.random() < 2 ? { kind: "rect", width: 2, height: 3 } : { kind: "circle", radius: 1 };
const member: Shape = { kind: "circle", radius: 2 };
console.log(describe(whole));
console.log(describe(member));

// Objects of other types: laid out as a member is, with a property more, and
// with a member's properties in another order.
const alike = { kind: "rect", width: 4, height: 5 };
const wider = { kind: "circle", radius: 3, colour: "red" };
const reordered = { height: 6, kind: "rect", width: 7 };
console.log(describe(alike));
console.log(describe(wider));
console.log(describe(reordered));

// A member that holds the union, built out of objects of other types.
const items: Shape[] = [member, whole];
const nested = { kind: "group", label: "pair", items };
console.log(describe(nested));

// A document, held as `unknown` before anything says what it is.
const document: unknown = JSON.parse(
  '{"kind":"group","items":[{"kind":"rect","width":1,"height":2},{"kind":"group","items":[{"kind":"circle","radius":1}]}]}',
);
console.log(describe(document));
const list: unknown[] = JSON.parse('[{"kind":"circle","radius":4},{"kind":"rect","width":3,"height":3}]');
console.log(list.map(describe).join(" | "));

// A discriminant that is a number.
type Step = { code: 1; from: string } | { code: 2; to: string; hops: number };
function route(value: unknown): string {
  const step = value as Step;
  return step.code === 1 ? `from ${step.from}` : `to ${step.to} in ${step.hops}`;
}
console.log(route({ code: 2, to: "b", hops: 3 }));
console.log(route(JSON.parse('{"code":1,"from":"a"}')));

export {};
