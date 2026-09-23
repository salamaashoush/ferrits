// A class's constructor as a value keeps its statics: a generic function is
// compiled once per class it is handed, so `c.parameterDescriptors` inside one
// is that class's static, and an optional member the class has none of reads
// `undefined`. A value typed as a base's constructor reads the base's static
// where no class below it declares one of its own. This is the shape
// `registerProcessor` takes a processor in.
interface Desc {
  name: string;
  defaultValue?: number;
}
interface Impl {
  process(n: number): boolean;
}
interface Ctor {
  new (o: { scale: number }): Impl;
  parameterDescriptors?: Desc[];
}

class Gain {
  static get parameterDescriptors(): Desc[] {
    return [{ name: "gain", defaultValue: 1 }];
  }
  s: number;
  constructor(o: { scale: number }) {
    this.s = o.scale;
  }
  process(n: number): boolean {
    return n * this.s > 1;
  }
}
class Plain {
  constructor(o: { scale: number }) {
    void o;
  }
  process(n: number): boolean {
    return n > 0;
  }
}

const made: Impl[] = [];
function register<C extends Ctor>(name: string, c: C): void {
  const d = c.parameterDescriptors ?? [];
  console.log(name, d.length, d.map((x) => `${x.name}:${x.defaultValue ?? 0}`).join(","));
  made.push(new c({ scale: 3 }));
}
register("gain", Gain);
register("plain", Plain);
console.log(made.map((m) => m.process(1)).join(" "));

class Base {
  static tag = "base";
}
class Sub extends Base {}
function read(c: typeof Base): string {
  return c.tag;
}
const K = Gain;
console.log(read(Base), read(Sub), K.parameterDescriptors.length);
