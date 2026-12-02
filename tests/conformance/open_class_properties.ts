// Opt-in open classes (`class_rest_slot`): declared fields stay at fixed
// offsets while dynamic/undeclared properties live in a lazy overflow record
// shared across the inheritance hierarchy with full RC, `in`, `delete`, and
// `Object.keys` / `Object.entries`.

class BaseNode {
  [key: string]: unknown;
  id: number;
  name: string;

  constructor(id: number, name: string) {
    this.id = id;
    this.name = name;
  }

  attach(key: string, value: unknown): void {
    this[key] = value;
  }

  read(key: string): unknown {
    return this[key];
  }
}

class MeshNode extends BaseNode {
  vertices: number;
  constructor(id: number, name: string, vertices: number) {
    super(id, name);
    this.vertices = vertices;
  }
}

const b = new BaseNode(1, "root");
b.attach("tag", "scene");
b.extra = 42;
// Dynamic write to a declared field goes to the fixed field slot:
b["name"] = "world";
console.log(b.id, b.name, b.read("id"), b.read("name"), b.read("tag"), b.extra, b.read("missing"));
console.log("id" in b, "tag" in b, "extra" in b, "missing" in b);
console.log(Object.keys(b).join(","));

delete b.extra;
delete b["tag"];
console.log("tag" in b, "extra" in b, b.extra, Object.keys(b).join(","));

// Subclass shares the same open prefix via BaseNode:
const m = new MeshNode(2, "quad", 4);
const asBase: BaseNode = m;
asBase.attach("shader", "pbr");
asBase["vertices"] = 6;
console.log(m.id, m.name, m.vertices, m.read("shader"), asBase.read("vertices"));
console.log(Object.keys(m).join(","));
