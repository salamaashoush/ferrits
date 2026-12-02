// Conformance test for Phase 4: first-class dynamic constructor values
// (`new anyCtor(...)`, union of constructors, and dynamic `x instanceof Ctor`).

class Renderer {
  tag: string;
  constructor(tag: string) {
    this.tag = tag;
  }
}

class Pipe {
  name: string;
  renderer: Renderer;
  constructor(renderer: Renderer, name = "base") {
    this.renderer = renderer;
    this.name = name;
  }
  run(): string {
    return this.name + "@" + this.renderer.tag;
  }
}

class GraphicsPipe extends Pipe {
  scale: number;
  constructor(renderer: Renderer, scale = 2) {
    super(renderer, "graphics");
    this.scale = scale;
  }
  override run(): string {
    return this.name + ":" + this.scale + "@" + this.renderer.tag;
  }
}

// Only ever instantiated dynamically via `any`!
class MeshPipe extends Pipe {
  verts: number;
  constructor(renderer: Renderer, verts = 3) {
    super(renderer, "mesh");
    this.verts = verts;
  }
  override run(): string {
    return this.name + ":" + this.verts + "@" + this.renderer.tag;
  }
}

// 1. PixiJS-style extension registry storing constructors as `any`
const registry: any[] = [];
function registerExtension(name: string, ref: any): void {
  registry.push({ name, ref });
}
registerExtension("gfx", GraphicsPipe);
registerExtension("mesh", MeshPipe);

const r = new Renderer("wgpu");
const instances: any[] = [];
for (let i = 0; i < registry.length; i++) {
  const Ctor: any = registry[i].ref;
  instances.push(new Ctor(r, (i + 1) * 10));
}
console.log("runs:", instances[0].run(), instances[1].run());

// 2. Union of concrete constructors
function makePipe(useMesh: boolean): Pipe {
  const C = useMesh ? MeshPipe : GraphicsPipe;
  return new C(r, 7);
}
console.log("union:", makePipe(false).run(), makePipe(true).run());

// 3. Dynamic `instanceof` with typed constructor vars & `any` constructor params
function checkInst(x: any, C: any): boolean {
  return x instanceof C;
}
const BaseCtor = Pipe;
const GfxCtor = GraphicsPipe;
const MeshCtor = MeshPipe;
console.log(
  "inst:",
  instances[0] instanceof BaseCtor,
  instances[0] instanceof GfxCtor,
  instances[0] instanceof MeshCtor,
  checkInst(instances[1], Pipe),
  checkInst(instances[1], MeshPipe),
  checkInst(instances[1], GraphicsPipe),
  checkInst(42, Pipe),
);

// 4. Non-callable RHS in `instanceof` throws TypeError
try {
  checkInst(instances[0], 123);
  console.log("bad inst: no throw");
} catch (e: any) {
  console.log("bad inst:", e instanceof TypeError);
}
