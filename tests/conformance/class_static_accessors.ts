// A static getter and setter are functions of the class's, called where the
// property is read or written, and inherited the way a static field is. A
// static method or getter with no return annotation answers what its body
// returns, as an instance one does. `static get parameterDescriptors()` is
// how every AudioWorklet processor declares its parameters.
interface Desc {
  name: string;
  defaultValue?: number;
}

class Base {
  static count = 2;
  static get label(): string {
    return "base" + Base.count;
  }
  static set label(v: string) {
    Base.count = v.length;
  }
  static get twice() {
    return Base.count * 2;
  }
  static make() {
    return new Base();
  }
}

class Processor extends Base {
  static get parameterDescriptors(): Desc[] {
    return [{ name: "gain", defaultValue: 1 }, { name: "frequency" }];
  }
}

const descriptors = Processor.parameterDescriptors;
console.log(descriptors.length, descriptors.map((d) => `${d.name}=${d.defaultValue ?? 0}`).join(" "));
console.log(Processor.label, Processor.twice, Base.make() instanceof Base);
Base.label = "hello";
console.log(Base.label, Processor.label, Base.count, Processor.twice);
