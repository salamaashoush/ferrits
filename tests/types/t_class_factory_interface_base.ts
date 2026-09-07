// A factory typed against an interface: its `new` is declared to answer a
// layout, and no class carries that layout. Effect writes it everywhere,
// `Context.Service<Self, S>()(id)` answering a `ServiceClass` whose `new`
// makes a `ServiceClass.Shape`, and fourteen of its classes extend one.
//
// The layout is named, so the class standing for it is a name for what is
// already there. A member of the interface that is not its `new` is a static,
// which is what the derived class reads through its own name.
interface Instance { readonly key: string }
interface Factory {
  new (k: string): Instance;
  readonly tag: string;
}

class Impl {
  readonly key: string;
  static readonly tag: string = "made";
  constructor(k: string) { this.key = k; }
}
function make(): Factory { return Impl as unknown as Factory; }

class Derived extends make() {
  constructor() { super("derived"); }
  describe(): string { return "derived:" + this.key; }
}

const d = new Derived();
console.log(d.key, d.describe(), Derived.tag);
