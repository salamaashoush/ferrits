// An overloaded method called on a subclass answers what the matching
// overload declares, as it does on the class that declared it: the chain
// `a.link(b).link(c)` reads each link's node, not the implementation's
// union. Over a runtime base too, which is how `AudioNode.connect` is written.
class Param {
  v = 1;
}

class Link {
  name: string;
  constructor(name: string) {
    this.name = name;
  }
  link(to: Link, n?: number): Link;
  link(to: Param): void;
  link(to: Link | Param, n: number = 0): Link | undefined {
    if (to instanceof Param) {
      to.v += n;
      return undefined;
    }
    console.log(this.name, "->", to.name);
    return to;
  }
}

class Sub extends Link {}

class Hop extends EventTarget {
  hop(to: Hop): Hop;
  hop(to: number): void;
  hop(to: Hop | number): Hop | undefined {
    return typeof to === "number" ? undefined : to;
  }
}

class SubHop extends Hop {}

const a = new Sub("a");
const b = new Sub("b");
const c = new Link("c");
a.link(b).link(c);
a.link(new Param());
const e = new SubHop();
console.log(e.hop(new Hop()).hop(new Hop()) instanceof Hop);
